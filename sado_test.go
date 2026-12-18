package sado

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/coder/websocket"
)

func TestTranscribeBytes(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v1/transcribe" || r.Method != http.MethodPost {
			http.NotFound(w, r)
			return
		}
		if got := r.Header.Get("Authorization"); got != "Bearer k1" {
			t.Errorf("auth header %q", got)
		}
		if r.URL.Query().Get("lang") != "uz" || r.URL.Query().Get("beam") != "1" || r.URL.Query().Get("format") != "json" {
			t.Errorf("query %q", r.URL.RawQuery)
		}
		f, h, err := r.FormFile("file")
		if err != nil {
			t.Fatal(err)
		}
		b, _ := io.ReadAll(f)
		if string(b) != "AUDIO" || h.Filename != "v.ogg" {
			t.Errorf("file %q %q", b, h.Filename)
		}
		json.NewEncoder(w).Encode(map[string]any{
			"text": "Salom dunyo.", "language": "uz-Latn", "language_name": "Uzbek (Latin)", "duration": 1.5,
			"segments": []map[string]any{{"start": 0.1, "end": 1.2, "text": "Salom dunyo."}},
			"words":    []map[string]any{{"text": "Salom", "start": 0.1, "end": 0.5}, {"text": "dunyo.", "start": 0.6, "end": 1.2}},
		})
	}))
	defer srv.Close()
	c := New(srv.URL, WithAPIKey("k1"))
	res, err := c.TranscribeBytes(context.Background(), []byte("AUDIO"), "v.ogg", Lang("uz"), Beam(1))
	if err != nil {
		t.Fatal(err)
	}
	if res.Text != "Salom dunyo." || res.Language != "uz-Latn" || len(res.Words) != 2 {
		t.Fatalf("%+v", res)
	}
	if !strings.HasPrefix(res.SRT(), "1\n00:00:00,100 --> 00:00:01,200\nSalom dunyo.\n") {
		t.Errorf("srt %q", res.SRT())
	}
	if !strings.HasPrefix(res.VTT(), "WEBVTT\n\n00:00:00.100 --> 00:00:01.200\n") {
		t.Errorf("vtt %q", res.VTT())
	}
}

func TestErrorsAndRetries(t *testing.T) {
	var calls atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		n := calls.Add(1)
		w.Header().Set("Content-Type", "application/json")
		switch {
		case strings.Contains(r.URL.RawQuery, "lang=xx"):
			w.WriteHeader(400)
			io.WriteString(w, `{"error":{"code":"unknown_language","message":"unknown language: xx"}}`)
		case n == 1:
			w.WriteHeader(503)
			io.WriteString(w, `{"error":{"code":"busy","message":"the server is busy"}}`)
		default:
			io.WriteString(w, `{"text":"ok"}`)
		}
	}))
	defer srv.Close()
	c := New(srv.URL)
	// busy once, then fine: retried
	res, err := c.TranscribeBytes(context.Background(), []byte("A"), "", Lang("uz"))
	if err != nil || res.Text != "ok" || calls.Load() != 2 {
		t.Fatalf("res=%v err=%v calls=%d", res, err, calls.Load())
	}
	// a bad request is not retried
	_, err = c.TranscribeBytes(context.Background(), []byte("A"), "", Lang("xx"))
	var e *Error
	if !errors.As(err, &e) || e.Code != "unknown_language" || e.StatusCode != 400 || IsRetryable(err) {
		t.Fatalf("err %v", err)
	}
}

func TestStream(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Query().Get("encoding") != "pcm_s16le" || r.URL.Query().Get("lang") != "ru" {
			t.Errorf("query %q", r.URL.RawQuery)
		}
		conn, err := websocket.Accept(w, r, nil)
		if err != nil {
			t.Error(err)
			return
		}
		defer conn.CloseNow()
		ctx := context.Background()
		send := func(s string) { conn.Write(ctx, websocket.MessageText, []byte(s)) }
		send(`{"type":"ready"}`)
		send(`{"type":"language","language":"ru","languages":["ru"],"name":"Russian"}`)
		total := 0
		for {
			typ, b, err := conn.Read(ctx)
			if err != nil {
				return
			}
			if typ == websocket.MessageBinary {
				total += len(b)
				send(`{"type":"partial","text":"привет"}`)
				continue
			}
			if strings.Contains(string(b), `"end"`) {
				if total != 8 {
					t.Errorf("got %d bytes of audio", total)
				}
				send(`{"type":"sentence","text":"Привет, мир.","start":0.1,"end":1}`)
				send(`{"type":"final","text":"Привет, мир.","duration":1.2}`)
				conn.Close(websocket.StatusNormalClosure, "")
				return
			}
		}
	}))
	defer srv.Close()
	c := New(srv.URL)
	s, err := c.Stream(context.Background(), Lang("ru"), WithEncoding(PCM16))
	if err != nil {
		t.Fatal(err)
	}
	if err := s.WritePCM16([]int16{1, 2, 3, 4}); err != nil {
		t.Fatal(err)
	}
	final, err := s.Close()
	if err != nil || final != "Привет, мир." {
		t.Fatalf("final %q err %v", final, err)
	}
	var kinds []string
	for e := range s.Events() {
		kinds = append(kinds, e.Type)
	}
	if strings.Join(kinds, ",") != "ready,language,partial,sentence,final" {
		t.Errorf("events %v", kinds)
	}
	if s.Text() != "Привет, мир." || s.Language() != "ru" {
		t.Errorf("text %q lang %q", s.Text(), s.Language())
	}
}

func TestStreamRefused(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		w.WriteHeader(401)
		io.WriteString(w, `{"error":{"code":"unauthorized","message":"missing or wrong API key"}}`)
	}))
	defer srv.Close()
	_, err := New(srv.URL).Stream(context.Background())
	var e *Error
	if !errors.As(err, &e) || e.StatusCode != 401 {
		t.Fatalf("err %v", err)
	}
}

// Against a real server: SADO_TEST_URL=http://localhost:7272 SADO_TEST_AUDIO=speech.wav go test -run Live -v
func TestLive(t *testing.T) {
	base, audio := os.Getenv("SADO_TEST_URL"), os.Getenv("SADO_TEST_AUDIO")
	if base == "" || audio == "" {
		t.Skip("SADO_TEST_URL and SADO_TEST_AUDIO not set")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Minute)
	defer cancel()
	c := New(base, WithAPIKey(os.Getenv("SADO_API_KEY")))
	if err := c.Health(ctx); err != nil {
		t.Fatal(err)
	}
	langs, err := c.Languages(ctx)
	if err != nil || len(langs.Installed()) == 0 {
		t.Fatalf("languages %v %v", langs, err)
	}
	res, err := c.TranscribeFile(ctx, audio)
	if err != nil {
		t.Fatal(err)
	}
	t.Logf("file: %s (%s, %.1fs in %.2fs)", res.Text, res.Language, res.Duration, res.ProcessingTime)
	if strings.TrimSpace(res.Text) == "" {
		t.Fatal("empty text")
	}

	// the same audio live, as 16 kHz PCM16 in 100 ms chunks, 4x faster than real time
	pcm, err := exec.CommandContext(ctx, "ffmpeg", "-nostdin", "-loglevel", "error", "-i", audio, "-ac", "1", "-ar", "16000", "-f", "s16le", "pipe:1").Output()
	if err != nil {
		t.Skipf("ffmpeg: %v", err)
	}
	s, err := c.Stream(ctx)
	if err != nil {
		t.Fatal(err)
	}
	go func() {
		for e := range s.Events() {
			if e.Type != "partial" {
				t.Logf("event %s %s %s", e.Type, e.Language, e.Text)
			}
		}
	}()
	for i := 0; i < len(pcm); i += 3200 {
		if _, err := s.Write(pcm[i:min(i+3200, len(pcm))]); err != nil {
			t.Fatal(err)
		}
		time.Sleep(25 * time.Millisecond)
	}
	final, err := s.Close()
	if err != nil {
		t.Fatal(err)
	}
	t.Logf("stream: %s", final)
	if strings.TrimSpace(final) == "" {
		t.Fatal("empty final text")
	}

	// compressed, as a browser's MediaRecorder sends it: ogg/opus bytes, decoded by the server
	ogg, err := exec.CommandContext(ctx, "ffmpeg", "-nostdin", "-loglevel", "error", "-i", audio, "-c:a", "libopus", "-f", "ogg", "pipe:1").Output()
	if err != nil {
		t.Skipf("ffmpeg opus: %v", err)
	}
	s, err = c.Stream(ctx, WithEncoding(Ogg))
	if err != nil {
		t.Fatal(err)
	}
	for i := 0; i < len(ogg); i += 4096 {
		if _, err := s.Write(ogg[i:min(i+4096, len(ogg))]); err != nil {
			t.Fatal(err)
		}
	}
	final, err = s.Close()
	if err != nil || strings.TrimSpace(final) == "" {
		t.Fatalf("ogg stream: %q %v", final, err)
	}
	t.Logf("ogg stream: %s", final)
}
