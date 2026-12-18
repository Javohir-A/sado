package sado

import (
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"math"
	"net/http"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/coder/websocket"
)

// Encoding is the format of the audio written to a Stream.
type Encoding string

const (
	PCM16   Encoding = "pcm_s16le" // signed 16-bit little-endian, mono (the default)
	Float32 Encoding = "pcm_f32le" // 32-bit float little-endian, mono
	WebM    Encoding = "webm"      // a container stream (browser MediaRecorder webm/opus, ogg, mp3, ...): the server decodes it
	Ogg     Encoding = "ogg"
)

// WithEncoding sets the format of the audio written to a Stream (default PCM16).
func WithEncoding(e Encoding) Option { return func(p *params) { p.encoding = e } }

// SampleRate sets the sample rate of PCM written to a Stream (default 16000; the server resamples others).
func SampleRate(hz int) Option { return func(p *params) { p.sampleRate = hz } }

// Event is something a Stream heard.
//
//	ready     the server accepted the stream
//	language  the language it recognizes in (Language, Languages, Name)
//	partial   the words not final yet (Text); each partial replaces the previous one
//	sentence  a sentence became final (Text, Start, End); after it the partial is empty
//	eou       a pause: P is how sure the model is that the speaker has finished
//	final     the whole text once the audio has ended (Text, Duration)
//	error     the server failed (Code, Message)
type Event struct {
	Type      string   `json:"type"`
	Text      string   `json:"text,omitempty"`
	Language  string   `json:"language,omitempty"`
	Languages []string `json:"languages,omitempty"`
	Name      string   `json:"name,omitempty"`
	Start     float64  `json:"start,omitempty"`
	End       float64  `json:"end,omitempty"`
	P         float64  `json:"p,omitempty"`
	Duration  float64  `json:"duration,omitempty"`
	Code      string   `json:"code,omitempty"`
	Message   string   `json:"message,omitempty"`
}

// Stream is live recognition over a WebSocket: Write audio as it is recorded, read Events, Close for the final
// text. Write and Close may be called from another goroutine than the one reading Events.
type Stream struct {
	conn   *websocket.Conn
	events chan Event
	done   chan struct{}
	ctx    context.Context
	cancel context.CancelFunc
	wmu    sync.Mutex

	mu        sync.Mutex
	sentences []string
	partial   string
	language  string
	final     *Event
	err       error
	dropped   int
}

// Stream opens live recognition. Options: Lang, UzbekVariant, OfficialApostrophe, Beam, WithEncoding, SampleRate.
func (c *Client) Stream(ctx context.Context, opts ...Option) (*Stream, error) {
	p := collect(opts)
	q := p.query()
	if p.encoding != "" {
		q.Set("encoding", string(p.encoding))
	}
	if p.sampleRate > 0 {
		q.Set("sample_rate", strconv.Itoa(p.sampleRate))
	}
	u := c.endpoint("/v1/stream", q)
	u = "ws" + strings.TrimPrefix(u, "http")
	h := http.Header{}
	c.auth(h)
	conn, resp, err := websocket.Dial(ctx, u, &websocket.DialOptions{HTTPHeader: h, HTTPClient: c.http})
	if err != nil {
		if resp != nil && resp.StatusCode != http.StatusSwitchingProtocols {
			var e struct {
				Error struct {
					Code    string `json:"code"`
					Message string `json:"message"`
				} `json:"error"`
			}
			if resp.Body != nil {
				b, _ := io.ReadAll(io.LimitReader(resp.Body, 64<<10))
				if json.Unmarshal(b, &e) == nil && e.Error.Message != "" {
					return nil, &Error{StatusCode: resp.StatusCode, Code: e.Error.Code, Message: e.Error.Message}
				}
			}
			return nil, &Error{StatusCode: resp.StatusCode, Message: err.Error()}
		}
		return nil, err
	}
	conn.SetReadLimit(16 << 20)
	sctx, cancel := context.WithCancel(context.Background())
	s := &Stream{conn: conn, events: make(chan Event, 256), done: make(chan struct{}), ctx: sctx, cancel: cancel}
	go s.read()
	return s, nil
}

func (s *Stream) read() {
	defer close(s.done)
	defer close(s.events)
	for {
		typ, b, err := s.conn.Read(s.ctx)
		if err != nil {
			s.mu.Lock()
			if s.final == nil && s.err == nil && websocket.CloseStatus(err) != websocket.StatusNormalClosure {
				s.err = err
			}
			s.mu.Unlock()
			return
		}
		if typ != websocket.MessageText {
			continue
		}
		var e Event
		if json.Unmarshal(b, &e) != nil {
			continue
		}
		s.mu.Lock()
		switch e.Type {
		case "language":
			s.language = e.Language
		case "partial":
			s.partial = e.Text
		case "sentence":
			s.sentences = append(s.sentences, e.Text)
			s.partial = ""
		case "final":
			f := e
			s.final = &f
		case "error":
			s.err = &Error{Code: e.Code, Message: e.Message}
		}
		s.mu.Unlock()
		// nobody reading Events must not stall the stream: when the buffer is full, events are dropped
		select {
		case s.events <- e:
		default:
			s.mu.Lock()
			s.dropped++
			s.mu.Unlock()
		}
	}
}

// Events delivers what the server hears; it is closed after the final text (or an error). It is buffered: if it
// is not read, events are dropped, and Text and Close still work.
func (s *Stream) Events() <-chan Event { return s.events }

// Write sends audio in the stream's encoding (io.Writer: e.g. io.Copy from a microphone or ffmpeg).
func (s *Stream) Write(p []byte) (int, error) {
	if len(p) == 0 {
		return 0, nil
	}
	s.wmu.Lock()
	defer s.wmu.Unlock()
	if err := s.conn.Write(s.ctx, websocket.MessageBinary, p); err != nil {
		return 0, err
	}
	return len(p), nil
}

// WritePCM16 sends 16-bit samples (the stream must use PCM16).
func (s *Stream) WritePCM16(samples []int16) error {
	b := make([]byte, 2*len(samples))
	for i, v := range samples {
		binary.LittleEndian.PutUint16(b[2*i:], uint16(v))
	}
	_, err := s.Write(b)
	return err
}

// WriteFloat32 sends float samples in [-1, 1] (the stream must use Float32).
func (s *Stream) WriteFloat32(samples []float32) error {
	b := make([]byte, 4*len(samples))
	for i, v := range samples {
		binary.LittleEndian.PutUint32(b[4*i:], math.Float32bits(v))
	}
	_, err := s.Write(b)
	return err
}

// Text is everything heard so far: the final sentences and the words not final yet.
func (s *Stream) Text() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	parts := append([]string{}, s.sentences...)
	if s.partial != "" {
		parts = append(parts, s.partial)
	}
	return strings.Join(parts, " ")
}

// Language is the code of the language recognized ("" until the server has chosen).
func (s *Stream) Language() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.language
}

// Close ends the audio and waits (up to a minute) for the final text.
func (s *Stream) Close() (string, error) {
	ctx, cancel := context.WithTimeout(context.Background(), time.Minute)
	defer cancel()
	return s.CloseContext(ctx)
}

// CloseContext ends the audio and waits for the final text until ctx is done.
func (s *Stream) CloseContext(ctx context.Context) (string, error) {
	s.wmu.Lock()
	err := s.conn.Write(ctx, websocket.MessageText, []byte(`{"type":"end"}`))
	s.wmu.Unlock()
	if err == nil {
		select {
		case <-s.done:
		case <-ctx.Done():
			err = ctx.Err()
		}
	}
	s.Abort()
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.final != nil {
		return s.final.Text, nil
	}
	if s.err != nil {
		return "", s.err
	}
	if err == nil {
		err = errors.New("sado: the stream ended without a final text")
	}
	return "", err
}

// Abort drops the stream at once, without waiting for the final text.
func (s *Stream) Abort() {
	s.cancel()
	_ = s.conn.CloseNow()
}
