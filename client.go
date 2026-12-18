// Package sado is the Go client for a Sado server: self-hosted, offline speech-to-text for Uzbek, Russian,
// English and 70+ more languages (https://github.com/Javohir-A/sado).
//
// Transcribe a file:
//
//	c := sado.New("http://localhost:7272", sado.WithAPIKey(os.Getenv("SADO_API_KEY")))
//	res, err := c.TranscribeFile(ctx, "voice.ogg")
//	fmt.Println(res.Text)
//
// Live audio (dictation, calls): open a Stream, write PCM as it is recorded, read Events, Close for the final text.
package sado

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"strings"
	"time"
)

// Version of this client.
const Version = "0.1.0"

// DefaultURL is where a local Sado server listens.
const DefaultURL = "http://localhost:7272"

// Client talks to one Sado server. It is safe for concurrent use.
type Client struct {
	base    *url.URL
	apiKey  string
	http    *http.Client
	retries int
	ua      string
}

// ClientOption configures a Client.
type ClientOption func(*Client)

// WithAPIKey sets the key the server expects (one of its SADO_API_KEYS).
func WithAPIKey(key string) ClientOption {
	return func(c *Client) { c.apiKey = strings.TrimSpace(key) }
}

// WithHTTPClient replaces the HTTP client (proxies, custom TLS, transports). Its Timeout should be zero or long:
// a long recording takes a while; use a context deadline instead.
func WithHTTPClient(h *http.Client) ClientOption { return func(c *Client) { c.http = h } }

// WithRetries sets how many times a failed request is retried when the server is busy or unreachable
// (default 2; only for sources that can be read again: files, bytes, URLs).
func WithRetries(n int) ClientOption { return func(c *Client) { c.retries = max(n, 0) } }

// WithUserAgent sets the User-Agent sent to the server.
func WithUserAgent(ua string) ClientOption { return func(c *Client) { c.ua = ua } }

// New returns a client for the server at baseURL (e.g. "http://localhost:7272"; empty: DefaultURL).
func New(baseURL string, opts ...ClientOption) *Client {
	if strings.TrimSpace(baseURL) == "" {
		baseURL = DefaultURL
	}
	u, err := url.Parse(strings.TrimRight(strings.TrimSpace(baseURL), "/"))
	if err != nil || u.Host == "" {
		u = &url.URL{Scheme: "http", Host: strings.TrimRight(baseURL, "/")}
	}
	c := &Client{base: u, http: &http.Client{}, retries: 2, ua: "sado-go/" + Version}
	for _, o := range opts {
		o(c)
	}
	return c
}

// NewFromEnv returns a client for SADO_URL (default DefaultURL) with SADO_API_KEY.
func NewFromEnv(opts ...ClientOption) *Client {
	return New(os.Getenv("SADO_URL"), append([]ClientOption{WithAPIKey(os.Getenv("SADO_API_KEY"))}, opts...)...)
}

// Error is an error answer from the server.
type Error struct {
	StatusCode int    // HTTP status
	Code       string // stable code: "unknown_language", "language_not_installed", "busy", "unauthorized", ...
	Message    string // for people
}

func (e *Error) Error() string {
	if e.Code != "" {
		return fmt.Sprintf("sado: %s (%d %s)", e.Message, e.StatusCode, e.Code)
	}
	return fmt.Sprintf("sado: HTTP %d: %s", e.StatusCode, e.Message)
}

// IsRetryable reports whether trying again later may succeed: the server is busy, restarting or unreachable.
func IsRetryable(err error) bool {
	var e *Error
	if errors.As(err, &e) {
		return e.StatusCode == 429 || e.StatusCode == 502 || e.StatusCode == 503 || e.StatusCode == 504
	}
	var ne net.Error
	if errors.As(err, &ne) {
		return true
	}
	return errors.Is(err, io.ErrUnexpectedEOF) || errors.Is(err, io.EOF)
}

func (c *Client) endpoint(path string, q url.Values) string {
	u := *c.base
	u.Path = strings.TrimRight(u.Path, "/") + path
	if len(q) > 0 {
		u.RawQuery = q.Encode()
	}
	return u.String()
}

func (c *Client) auth(h http.Header) {
	h.Set("User-Agent", c.ua)
	if c.apiKey != "" {
		h.Set("Authorization", "Bearer "+c.apiKey)
	}
}

// do sends the request made by mk (called again for every retry) and decodes a JSON answer into out.
func (c *Client) do(ctx context.Context, retry bool, mk func() (*http.Request, error), out any) error {
	tries := 0
	for {
		req, err := mk()
		if err != nil {
			return err
		}
		c.auth(req.Header)
		err = c.once(req.WithContext(ctx), out)
		if err == nil || !retry || tries >= c.retries || !IsRetryable(err) || ctx.Err() != nil {
			return err
		}
		tries++
		select {
		case <-ctx.Done():
			return err
		case <-time.After(time.Duration(tries*tries) * time.Second):
		}
	}
}

func (c *Client) once(req *http.Request, out any) error {
	resp, err := c.http.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	body, err := io.ReadAll(io.LimitReader(resp.Body, 256<<20))
	if err != nil {
		return err
	}
	if resp.StatusCode >= 300 {
		var e struct {
			Error struct {
				Code    string `json:"code"`
				Message string `json:"message"`
			} `json:"error"`
		}
		if json.Unmarshal(body, &e) == nil && e.Error.Message != "" {
			return &Error{StatusCode: resp.StatusCode, Code: e.Error.Code, Message: e.Error.Message}
		}
		return &Error{StatusCode: resp.StatusCode, Message: strings.TrimSpace(string(body))}
	}
	if out == nil {
		return nil
	}
	if err := json.Unmarshal(body, out); err != nil {
		return fmt.Errorf("sado: bad answer from the server: %w", err)
	}
	return nil
}

// Health returns nil when the server answers.
func (c *Client) Health(ctx context.Context) error {
	return c.do(ctx, false, func() (*http.Request, error) {
		return http.NewRequest(http.MethodGet, c.endpoint("/healthz", nil), nil)
	}, nil)
}
