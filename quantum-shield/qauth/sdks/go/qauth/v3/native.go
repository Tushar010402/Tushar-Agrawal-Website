// Package v3 delegates all hybrid proof generation to the native Rust engine
// (qauth-client-v3). No classical fallback. The caller owns the child process.
package v3

import (
	"bufio"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"time"
)

const (
	maxRequest  = 131072
	maxResponse = 262144
)

// Options configure a NativeClient.
type Options struct {
	// ExpectedSHA256 pins the engine binary (64 hex characters). The file is
	// hashed before it is started and refused on mismatch.
	ExpectedSHA256 string
	// Timeout bounds each call; a native process that does not answer in
	// time is killed and the client becomes unusable. Default 10s.
	Timeout time.Duration
	// Env, when non-nil, is the engine's environment (e.g. a persistent
	// identity: QAUTH_CLIENT_KEY_FILE, QAUTH_CLIENT_KEK_FILE).
	Env []string
}

// NativeClient is one trusted engine process. Never log its IPC.
type NativeClient struct {
	mu      sync.Mutex
	cmd     *exec.Cmd
	input   io.WriteCloser
	lines   chan []byte
	timeout time.Duration
	closed  bool
}

// NewNativeClient starts the engine at an absolute path with default options.
func NewNativeClient(executable string) (*NativeClient, error) {
	return NewNativeClientWithOptions(executable, Options{})
}

// NewNativeClientFromEnv uses QAUTH_NATIVE_ENGINE and, when set,
// QAUTH_NATIVE_ENGINE_SHA256.
func NewNativeClientFromEnv(opts Options) (*NativeClient, error) {
	if digest := os.Getenv("QAUTH_NATIVE_ENGINE_SHA256"); digest != "" {
		opts.ExpectedSHA256 = digest
	}
	return NewNativeClientWithOptions(os.Getenv("QAUTH_NATIVE_ENGINE"), opts)
}

func fileSHA256(path string) (string, error) {
	f, err := os.Open(path)
	if err != nil {
		return "", err
	}
	defer f.Close()
	h := sha256.New()
	if _, err := io.Copy(h, f); err != nil {
		return "", err
	}
	return hex.EncodeToString(h.Sum(nil)), nil
}

// NewNativeClientWithOptions starts the engine at an absolute path.
func NewNativeClientWithOptions(executable string, opts Options) (*NativeClient, error) {
	if !filepath.IsAbs(executable) {
		return nil, errors.New("absolute verified executable path required")
	}
	if opts.Timeout == 0 {
		opts.Timeout = 10 * time.Second
	}
	if opts.Timeout < 0 || opts.Timeout > 300*time.Second {
		return nil, errors.New("timeout must be between 0 and 300 seconds")
	}
	if opts.ExpectedSHA256 != "" {
		want := strings.ToLower(opts.ExpectedSHA256)
		if _, err := hex.DecodeString(want); err != nil || len(want) != 64 {
			return nil, errors.New("expected SHA-256 must be 64 hex characters")
		}
		got, err := fileSHA256(executable)
		if err != nil || subtle.ConstantTimeCompare([]byte(got), []byte(want)) != 1 {
			return nil, errors.New("native engine digest mismatch")
		}
	}
	cmd := exec.Command(executable)
	if opts.Env != nil {
		cmd.Env = opts.Env
	}
	ownProcessGroup(cmd)
	in, err := cmd.StdinPipe()
	if err != nil {
		return nil, err
	}
	out, err := cmd.StdoutPipe()
	if err != nil {
		in.Close()
		return nil, err
	}
	if err = cmd.Start(); err != nil {
		in.Close()
		return nil, err
	}
	c := &NativeClient{cmd: cmd, input: in, lines: make(chan []byte, 1), timeout: opts.Timeout}
	go c.read(out)
	return c, nil
}

func (c *NativeClient) read(out io.Reader) {
	scanner := bufio.NewScanner(out)
	scanner.Buffer(make([]byte, 4096), maxResponse)
	for scanner.Scan() {
		line := append([]byte(nil), scanner.Bytes()...)
		c.lines <- line
	}
	close(c.lines)
}

// Call performs one framed request. Do not log fields or returned secrets.
func (c *NativeClient) Call(operation string, fields map[string]any) (map[string]any, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.closed {
		return nil, errors.New("native client closed; reauthenticate")
	}
	request := map[string]any{"op": operation}
	for k, v := range fields {
		if k == "op" {
			return nil, errors.New("reserved operation field")
		}
		request[k] = v
	}
	data, err := json.Marshal(request)
	if err != nil {
		return nil, errors.New("invalid request")
	}
	if len(data)+1 > maxRequest {
		return nil, errors.New("request too large")
	}
	data = append(data, '\n')
	n, err := c.input.Write(data)
	if err != nil || n != len(data) {
		c.closeLocked()
		return nil, errors.New("native client unavailable; reauthenticate")
	}
	var line []byte
	select {
	case l, ok := <-c.lines:
		if !ok {
			c.closeLocked()
			return nil, errors.New("native client unavailable; reauthenticate")
		}
		line = l
	case <-time.After(c.timeout):
		c.closeLocked()
		return nil, errors.New("native client unavailable; reauthenticate")
	}
	var response struct {
		OK    bool           `json:"ok"`
		Value map[string]any `json:"value"`
	}
	if json.Unmarshal(line, &response) != nil {
		c.closeLocked()
		return nil, errors.New("native client unavailable; reauthenticate")
	}
	if !response.OK || response.Value == nil {
		return nil, errors.New("QAuth request rejected")
	}
	return response.Value, nil
}

func (c *NativeClient) closeLocked() {
	if c.closed {
		return
	}
	c.closed = true
	c.input.Close()
	killProcessGroup(c.cmd)
	_ = c.cmd.Wait()
}

// Close kills the engine; the client cannot be reused.
func (c *NativeClient) Close() { c.mu.Lock(); defer c.mu.Unlock(); c.closeLocked() }
