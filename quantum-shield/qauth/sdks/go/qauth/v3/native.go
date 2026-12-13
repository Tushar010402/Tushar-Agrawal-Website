// Package v3 delegates all hybrid proof generation to the native Rust engine.
// No classical fallback. The caller must securely own the child process.
package v3

import (
	"bufio"
	"encoding/json"
	"errors"
	"io"
	"os/exec"
	"path/filepath"
	"sync"
)

type NativeClient struct {
	mu     sync.Mutex
	cmd    *exec.Cmd
	input  io.WriteCloser
	output *bufio.Scanner
	closed bool
}

func NewNativeClient(executable string) (*NativeClient, error) {
	if !filepath.IsAbs(executable) {
		return nil, errors.New("absolute verified executable path required")
	}
	cmd := exec.Command(executable)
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
	scanner := bufio.NewScanner(out)
	scanner.Buffer(make([]byte, 4096), 262144)
	return &NativeClient{cmd: cmd, input: in, output: scanner}, nil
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
	if len(data)+1 > 131072 {
		return nil, errors.New("request too large")
	}
	data = append(data, '\n')
	n, err := c.input.Write(data)
	if err != nil || n != len(data) {
		c.closeLocked()
		return nil, errors.New("native client unavailable; reauthenticate")
	}
	if !c.output.Scan() {
		c.closeLocked()
		return nil, errors.New("native client unavailable; reauthenticate")
	}
	var response struct {
		OK    bool           `json:"ok"`
		Value map[string]any `json:"value"`
	}
	if json.Unmarshal(c.output.Bytes(), &response) != nil {
		c.closeLocked()
		return nil, errors.New("invalid native response")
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
	_ = c.cmd.Process.Kill()
	_ = c.cmd.Wait()
}
func (c *NativeClient) Close() { c.mu.Lock(); defer c.mu.Unlock(); c.closeLocked() }
