//go:build unix

package v3

import (
	"crypto/sha256"
	"encoding/hex"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

const okEngine = `while read line; do echo '{"ok":true,"value":{"key_id":"ab"}}'; done`

func fakeEngine(t *testing.T, body string) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "fake-engine")
	if err := os.WriteFile(path, []byte("#!/bin/sh\n"+body+"\n"), 0o700); err != nil {
		t.Fatal(err)
	}
	return path
}

func TestRoundTripAndClose(t *testing.T) {
	c, err := NewNativeClient(fakeEngine(t, okEngine))
	if err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 2; i++ {
		v, err := c.Call("public_keys", nil)
		if err != nil || v["key_id"] != "ab" {
			t.Fatalf("call %d: %v %v", i, v, err)
		}
	}
	c.Close()
	if _, err := c.Call("public_keys", nil); err == nil || !strings.Contains(err.Error(), "closed") {
		t.Fatalf("closed client must refuse: %v", err)
	}
}

func TestRefusesRelativePathAndReservedField(t *testing.T) {
	if _, err := NewNativeClient("fake-engine"); err == nil {
		t.Fatal("relative path accepted")
	}
	c, _ := NewNativeClient(fakeEngine(t, okEngine))
	defer c.Close()
	if _, err := c.Call("x", map[string]any{"op": "y"}); err == nil {
		t.Fatal("reserved field accepted")
	}
}

func TestMalformedResponsesKillTheClient(t *testing.T) {
	for _, body := range []string{
		"read line; echo 'not json'",
		"read line; exit 0",
		"read line; head -c 300000 /dev/zero | tr '\\0' 'a'; echo",
	} {
		c, err := NewNativeClient(fakeEngine(t, body))
		if err != nil {
			t.Fatal(err)
		}
		if _, err := c.Call("public_keys", nil); err == nil || !strings.Contains(err.Error(), "unavailable") {
			t.Fatalf("%q: expected unavailable, got %v", body, err)
		}
		if _, err := c.Call("public_keys", nil); err == nil || !strings.Contains(err.Error(), "closed") {
			t.Fatalf("%q: client must be closed after failure", body)
		}
	}
}

func TestRejectionsAreErrors(t *testing.T) {
	for _, line := range []string{`{"ok":false,"error":"invalid_request"}`, `{"ok":true,"value":[1]}`, `{"ok":true}`} {
		c, _ := NewNativeClient(fakeEngine(t, "while read l; do echo '"+line+"'; done"))
		if _, err := c.Call("public_keys", nil); err == nil {
			t.Fatalf("%s accepted", line)
		}
		c.Close()
	}
}

func TestDeadlineKillsAHungEngine(t *testing.T) {
	c, _ := NewNativeClientWithOptions(fakeEngine(t, "read line; sleep 30"), Options{Timeout: 500 * time.Millisecond})
	start := time.Now()
	if _, err := c.Call("public_keys", nil); err == nil {
		t.Fatal("hung engine answered")
	}
	if time.Since(start) > 5*time.Second {
		t.Fatal("deadline not enforced")
	}
	c.Close()
}

func TestDigestPinningAndEnv(t *testing.T) {
	path := fakeEngine(t, okEngine)
	data, _ := os.ReadFile(path)
	sum := sha256.Sum256(data)
	good := hex.EncodeToString(sum[:])
	c, err := NewNativeClientWithOptions(path, Options{ExpectedSHA256: good})
	if err != nil {
		t.Fatal(err)
	}
	c.Close()
	if _, err := NewNativeClientWithOptions(path, Options{ExpectedSHA256: strings.Repeat("0", 64)}); err == nil {
		t.Fatal("digest mismatch accepted")
	}
	if _, err := NewNativeClientWithOptions(path, Options{ExpectedSHA256: "xyz"}); err == nil {
		t.Fatal("malformed digest accepted")
	}
	t.Setenv("QAUTH_NATIVE_ENGINE", path)
	t.Setenv("QAUTH_NATIVE_ENGINE_SHA256", good)
	c, err = NewNativeClientFromEnv(Options{})
	if err != nil {
		t.Fatal(err)
	}
	c.Close()
	t.Setenv("QAUTH_NATIVE_ENGINE_SHA256", strings.Repeat("1", 64))
	if _, err := NewNativeClientFromEnv(Options{}); err == nil {
		t.Fatal("env digest mismatch accepted")
	}
	body := `read line; echo "{\"ok\":true,\"value\":{\"v\":\"$QAUTH_CLIENT_PROFILE\"}}"`
	c, _ = NewNativeClientWithOptions(fakeEngine(t, body), Options{Env: append(os.Environ(), "QAUTH_CLIENT_PROFILE=phone-7")})
	defer c.Close()
	v, err := c.Call("public_keys", nil)
	if err != nil || v["v"] != "phone-7" {
		t.Fatalf("env not passed: %v %v", v, err)
	}
}
