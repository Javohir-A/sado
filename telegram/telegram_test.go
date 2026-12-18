package telegram

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/Javohir-A/sado"
)

func TestTranscribeMessage(t *testing.T) {
	const token = "123:SECRET"
	tg := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/bot" + token + "/getFile":
			if r.URL.Query().Get("file_id") != "VOICE1" {
				io.WriteString(w, `{"ok":false,"description":"Bad Request: invalid file_id"}`)
				return
			}
			io.WriteString(w, `{"ok":true,"result":{"file_id":"VOICE1","file_path":"voice/file_7.oga"}}`)
		case "/file/bot" + token + "/voice/file_7.oga":
			io.WriteString(w, "OGGDATA")
		default:
			http.NotFound(w, r)
		}
	}))
	defer tg.Close()
	sd := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		f, h, err := r.FormFile("file")
		if err != nil {
			t.Fatal(err)
		}
		b, _ := io.ReadAll(f)
		if string(b) != "OGGDATA" || h.Filename != "file_7.oga" {
			t.Errorf("got %q %q", b, h.Filename)
		}
		for k, v := range r.Header {
			if strings.Contains(strings.Join(v, ""), "SECRET") {
				t.Errorf("token sent to sado in %s", k)
			}
		}
		json.NewEncoder(w).Encode(map[string]any{"text": "Assalomu alaykum.", "language": "uz-Latn"})
	}))
	defer sd.Close()

	tr := New(sado.New(sd.URL), token)
	tr.APIURL = tg.URL
	res, err := tr.TranscribeMessage(context.Background(), json.RawMessage(`{"message_id":5,"voice":{"file_id":"VOICE1","duration":3}}`))
	if err != nil || res.Text != "Assalomu alaykum." {
		t.Fatalf("%v %v", res, err)
	}
	if _, err := tr.TranscribeMessage(context.Background(), []byte(`{"text":"hi"}`)); !errors.Is(err, ErrNoAudio) {
		t.Fatalf("text message: %v", err)
	}
	_, err = tr.TranscribeFileID(context.Background(), "NOPE")
	if err == nil || !strings.Contains(err.Error(), "invalid file_id") || strings.Contains(err.Error(), "SECRET") {
		t.Fatalf("bad file id: %v", err)
	}
	// an unreachable API must not print the token either
	tr.APIURL = "http://127.0.0.1:1"
	_, err = tr.TranscribeFileID(context.Background(), "VOICE1")
	if err == nil || strings.Contains(err.Error(), "SECRET") {
		t.Fatalf("unreachable: %v", err)
	}
}
