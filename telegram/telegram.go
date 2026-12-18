// Package telegram transcribes Telegram voice messages, audio files and video notes with a Sado server.
//
//	tr := telegram.New(sado.NewFromEnv(), os.Getenv("BOT_TOKEN"))
//	res, err := tr.TranscribeMessage(ctx, update.Message) // the message JSON of an update
//	if errors.Is(err, telegram.ErrNoAudio) { /* a text message */ }
//
// The file goes from Telegram to your bot and on to Sado; the bot token is never sent to Sado.
package telegram

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"path"
	"strings"

	"github.com/Javohir-A/sado"
)

// ErrNoAudio: the message has no voice, audio, video note, video or audio document.
var ErrNoAudio = errors.New("telegram: the message has no audio")

// Transcriber fetches files with the Bot API and transcribes them with Sado.
type Transcriber struct {
	Sado     *sado.Client
	BotToken string
	// APIURL of the Bot API (default https://api.telegram.org; a local Bot API server lifts the 20 MB limit).
	APIURL string
	HTTP   *http.Client
}

// New returns a Transcriber for the bot with this token.
func New(s *sado.Client, botToken string) *Transcriber {
	return &Transcriber{Sado: s, BotToken: botToken}
}

// File is the part of a Telegram file object this package uses.
type File struct {
	FileID   string `json:"file_id"`
	FileSize int64  `json:"file_size,omitempty"`
	MimeType string `json:"mime_type,omitempty"`
	FileName string `json:"file_name,omitempty"`
	Duration int    `json:"duration,omitempty"`
}

// Message is the part of a Telegram message this package uses (decode the message of an update into it).
type Message struct {
	Voice     *File `json:"voice,omitempty"`
	Audio     *File `json:"audio,omitempty"`
	VideoNote *File `json:"video_note,omitempty"`
	Video     *File `json:"video,omitempty"`
	Document  *File `json:"document,omitempty"`
}

// AudioFile is the file to transcribe in m: a voice message, audio, video note, video or an audio/video
// document; nil if there is none.
func (m *Message) AudioFile() *File {
	switch {
	case m == nil:
		return nil
	case m.Voice != nil:
		return m.Voice
	case m.Audio != nil:
		return m.Audio
	case m.VideoNote != nil:
		return m.VideoNote
	case m.Video != nil:
		return m.Video
	case m.Document != nil && (strings.HasPrefix(m.Document.MimeType, "audio/") || strings.HasPrefix(m.Document.MimeType, "video/")):
		return m.Document
	}
	return nil
}

// TranscribeMessage transcribes the audio of a message: a *Message, or the message JSON of an update
// (json.RawMessage / []byte).
func (t *Transcriber) TranscribeMessage(ctx context.Context, msg any, opts ...sado.Option) (*sado.Result, error) {
	var m *Message
	switch v := msg.(type) {
	case *Message:
		m = v
	case Message:
		m = &v
	case json.RawMessage:
		m = new(Message)
		if err := json.Unmarshal(v, m); err != nil {
			return nil, fmt.Errorf("telegram: %w", err)
		}
	case []byte:
		m = new(Message)
		if err := json.Unmarshal(v, m); err != nil {
			return nil, fmt.Errorf("telegram: %w", err)
		}
	default:
		return nil, fmt.Errorf("telegram: unsupported message type %T", msg)
	}
	f := m.AudioFile()
	if f == nil {
		return nil, ErrNoAudio
	}
	return t.TranscribeFileID(ctx, f.FileID, opts...)
}

// TranscribeFileID downloads a file by its file_id and transcribes it.
func (t *Transcriber) TranscribeFileID(ctx context.Context, fileID string, opts ...sado.Option) (*sado.Result, error) {
	b, name, err := t.Download(ctx, fileID)
	if err != nil {
		return nil, err
	}
	return t.Sado.TranscribeBytes(ctx, b, name, opts...)
}

// Download fetches a file by its file_id: its bytes and its name.
func (t *Transcriber) Download(ctx context.Context, fileID string) ([]byte, string, error) {
	if t.BotToken == "" {
		return nil, "", errors.New("telegram: no bot token")
	}
	api := strings.TrimRight(t.APIURL, "/")
	if api == "" {
		api = "https://api.telegram.org"
	}
	h := t.HTTP
	if h == nil {
		h = http.DefaultClient
	}
	var meta struct {
		OK          bool   `json:"ok"`
		Description string `json:"description"`
		Result      struct {
			FilePath string `json:"file_path"`
		} `json:"result"`
	}
	u := api + "/bot" + t.BotToken + "/getFile?file_id=" + url.QueryEscape(fileID)
	if err := t.get(ctx, h, u, 1<<20, func(r io.Reader) error { return json.NewDecoder(r).Decode(&meta) }); err != nil {
		return nil, "", err
	}
	if !meta.OK || meta.Result.FilePath == "" {
		d := meta.Description
		if strings.Contains(d, "too big") {
			d += " (the cloud Bot API serves files up to 20 MB; a local Bot API server has no such limit)"
		}
		return nil, "", fmt.Errorf("telegram: getFile: %s", d)
	}
	var b []byte
	fu := api + "/file/bot" + t.BotToken + "/" + meta.Result.FilePath
	if strings.HasPrefix(meta.Result.FilePath, "/") { // local Bot API server: an absolute path
		fu = api + "/file/bot" + t.BotToken + meta.Result.FilePath
	}
	err := t.get(ctx, h, fu, 2<<30, func(r io.Reader) (err error) {
		b, err = io.ReadAll(r)
		return err
	})
	if err != nil {
		return nil, "", err
	}
	return b, path.Base(meta.Result.FilePath), nil
}

// get fetches u; errors never show the bot token (Go puts the URL in them).
func (t *Transcriber) get(ctx context.Context, h *http.Client, u string, limit int64, read func(io.Reader) error) error {
	hide := func(err error) error {
		if err == nil {
			return nil
		}
		return errors.New("telegram: " + strings.ReplaceAll(err.Error(), t.BotToken, "<token>"))
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, u, nil)
	if err != nil {
		return hide(err)
	}
	resp, err := h.Do(req)
	if err != nil {
		return hide(err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK && !strings.Contains(u, "/getFile?") {
		return fmt.Errorf("telegram: download: HTTP %d", resp.StatusCode)
	}
	return hide(read(io.LimitReader(resp.Body, limit)))
}
