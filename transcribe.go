package sado

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"mime/multipart"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strconv"
	"strings"
)

// Option tunes a transcription or a stream.
type Option func(*params)

type params struct {
	lang       string
	uz         string
	apostrophe string
	beam       int
	paragraphs *bool
	words      *bool
	encoding   Encoding
	sampleRate int
}

func collect(opts []Option) params {
	var p params
	for _, o := range opts {
		o(&p)
	}
	return p
}

func (p params) query() url.Values {
	q := url.Values{}
	if p.lang != "" {
		q.Set("lang", p.lang)
	}
	if p.uz != "" {
		q.Set("uz", p.uz)
	}
	if p.apostrophe != "" {
		q.Set("apostrophe", p.apostrophe)
	}
	if p.beam > 0 {
		q.Set("beam", strconv.Itoa(p.beam))
	}
	if p.paragraphs != nil {
		q.Set("paragraphs", strconv.FormatBool(*p.paragraphs))
	}
	if p.words != nil {
		q.Set("words", strconv.FormatBool(*p.words))
	}
	return q
}

// Lang sets the language: "auto" (default: detected among the server's SADO_LANGS), "uz" (Latin), "uz-cyrl",
// "uz-mix" (Uzbek in Latin, Russian words in Cyrillic), "ru", "en", "de", ... or several of one model: "ru,en".
func Lang(code string) Option { return func(p *params) { p.lang = code } }

// UzbekVariant sets how auto-detected Uzbek is written: "uz-mix" (the server's usual default), "uz" or "uz-cyrl".
func UzbekVariant(v string) Option { return func(p *params) { p.uz = v } }

// OfficialApostrophe writes Uzbek oʻ gʻ with the official U+02BB instead of the plain '.
func OfficialApostrophe() Option { return func(p *params) { p.apostrophe = "official" } }

// Beam sets accuracy against speed: 4 (default) ... 1 (fastest).
func Beam(n int) Option { return func(p *params) { p.beam = n } }

// NoParagraphs keeps the text on one line (files only; streams are always one line).
func NoParagraphs() Option { f := false; return func(p *params) { p.paragraphs = &f } }

// NoWords leaves the word timings out of the answer (smaller JSON).
func NoWords() Option { f := false; return func(p *params) { p.words = &f } }

// Word is a recognized word with its time in the audio (seconds).
type Word struct {
	Text  string  `json:"text"`
	Start float64 `json:"start"`
	End   float64 `json:"end"`
}

// Segment is a subtitle-sized line of text (at most ~84 characters / 6 s).
type Segment struct {
	Start float64 `json:"start"`
	End   float64 `json:"end"`
	Text  string  `json:"text"`
}

// Result is a finished transcription.
type Result struct {
	Text           string    `json:"text"`            // paragraphs separated by blank lines (see NoParagraphs)
	Language       string    `json:"language"`        // model code: "uz-Latin-Russian", "ru", "en", "de", ...
	LanguageName   string    `json:"language_name"`   // "Russian", "Uzbek (Latin)", ...
	Duration       float64   `json:"duration"`        // seconds of audio
	ProcessingTime float64   `json:"processing_time"` // seconds the server spent
	Segments       []Segment `json:"segments"`
	Words          []Word    `json:"words"`
}

// SRT renders the segments as SubRip subtitles.
func (r *Result) SRT() string {
	var b strings.Builder
	for i, s := range r.Segments {
		fmt.Fprintf(&b, "%d\n%s --> %s\n%s\n\n", i+1, stamp(s.Start, ','), stamp(s.End, ','), s.Text)
	}
	return b.String()
}

// VTT renders the segments as WebVTT subtitles.
func (r *Result) VTT() string {
	var b strings.Builder
	b.WriteString("WEBVTT\n\n")
	for _, s := range r.Segments {
		fmt.Fprintf(&b, "%s --> %s\n%s\n\n", stamp(s.Start, '.'), stamp(s.End, '.'), s.Text)
	}
	return b.String()
}

func stamp(t float64, sep rune) string {
	if t < 0 {
		t = 0
	}
	ms := int64(t*1000 + 0.5)
	return fmt.Sprintf("%02d:%02d:%02d%c%03d", ms/3600000, ms/60000%60, ms/1000%60, sep, ms%1000)
}

// TranscribeFile transcribes an audio or video file (ogg, oga, mp3, m4a, wav, webm, mp4, ...).
func (c *Client) TranscribeFile(ctx context.Context, path string, opts ...Option) (*Result, error) {
	if _, err := os.Stat(path); err != nil {
		return nil, err
	}
	return c.upload(ctx, true, filepath.Base(path), func() (io.ReadCloser, error) { return os.Open(path) }, opts)
}

// TranscribeBytes transcribes audio held in memory; filename (e.g. "voice.ogg") is a hint for the format and may
// be empty.
func (c *Client) TranscribeBytes(ctx context.Context, audio []byte, filename string, opts ...Option) (*Result, error) {
	return c.upload(ctx, true, filename, func() (io.ReadCloser, error) { return io.NopCloser(bytes.NewReader(audio)), nil }, opts)
}

// Transcribe transcribes audio read from r (read once, so it is not retried); filename is a format hint.
func (c *Client) Transcribe(ctx context.Context, r io.Reader, filename string, opts ...Option) (*Result, error) {
	used := false
	return c.upload(ctx, false, filename, func() (io.ReadCloser, error) {
		if used {
			return nil, fmt.Errorf("sado: the reader was already used")
		}
		used = true
		return io.NopCloser(r), nil
	}, opts)
}

// TranscribeURL has the server download the audio from url (http/https; private networks are refused unless the
// server allows them) and transcribe it.
func (c *Client) TranscribeURL(ctx context.Context, audioURL string, opts ...Option) (*Result, error) {
	p := collect(opts)
	body := map[string]any{"url": audioURL}
	for k, v := range p.query() {
		body[k] = v[0]
	}
	b, err := json.Marshal(body)
	if err != nil {
		return nil, err
	}
	var res Result
	err = c.do(ctx, true, func() (*http.Request, error) {
		req, err := http.NewRequest(http.MethodPost, c.endpoint("/v1/transcribe", url.Values{"format": {"json"}}), bytes.NewReader(b))
		if err == nil {
			req.Header.Set("Content-Type", "application/json")
		}
		return req, err
	}, &res)
	if err != nil {
		return nil, err
	}
	return &res, nil
}

// upload streams the audio as multipart/form-data (no copy in memory).
func (c *Client) upload(ctx context.Context, retry bool, filename string, open func() (io.ReadCloser, error), opts []Option) (*Result, error) {
	p := collect(opts)
	q := p.query()
	q.Set("format", "json")
	if filename == "" {
		filename = "audio"
	}
	var res Result
	err := c.do(ctx, retry, func() (*http.Request, error) {
		src, err := open()
		if err != nil {
			return nil, err
		}
		pr, pw := io.Pipe()
		mw := multipart.NewWriter(pw)
		go func() {
			defer src.Close()
			part, err := mw.CreateFormFile("file", filename)
			if err == nil {
				_, err = io.Copy(part, src)
			}
			if err == nil {
				err = mw.Close()
			}
			pw.CloseWithError(err)
		}()
		req, err := http.NewRequest(http.MethodPost, c.endpoint("/v1/transcribe", q), pr)
		if err != nil {
			pr.Close()
			return nil, err
		}
		req.Header.Set("Content-Type", mw.FormDataContentType())
		return req, nil
	}, &res)
	if err != nil {
		return nil, err
	}
	return &res, nil
}

// Language is one language a server can recognize.
type Language struct {
	Code       string `json:"code"`        // what Lang takes: "uz-Latn", "ru", "de", ...
	Name       string `json:"name"`        // "Uzbek (Latin)", "Russian", ...
	Model      string `json:"model"`       // the model file it is in
	Installed  bool   `json:"installed"`   // usable now on this server
	AutoDetect bool   `json:"auto_detect"` // among what "auto" chooses from (SADO_LANGS)
}

// Model is one model file.
type Model struct {
	ID         string   `json:"id"`
	Languages  []string `json:"languages"`
	Installed  bool     `json:"installed"`
	Loaded     bool     `json:"loaded"`
	DownloadMB float64  `json:"download_mb"`
}

// Languages is what a server knows and has.
type Languages struct {
	AutoDetect   []string   `json:"auto_detect"`
	UzbekVariant string     `json:"uzbek_variant"`
	Languages    []Language `json:"languages"`
	Models       []Model    `json:"models"`
}

// Installed lists the languages usable now.
func (l *Languages) Installed() []Language {
	var out []Language
	for _, x := range l.Languages {
		if x.Installed {
			out = append(out, x)
		}
	}
	return out
}

// Languages returns the languages and models of the server.
func (c *Client) Languages(ctx context.Context) (*Languages, error) {
	var l Languages
	err := c.do(ctx, true, func() (*http.Request, error) {
		return http.NewRequest(http.MethodGet, c.endpoint("/v1/languages", nil), nil)
	}, &l)
	if err != nil {
		return nil, err
	}
	return &l, nil
}
