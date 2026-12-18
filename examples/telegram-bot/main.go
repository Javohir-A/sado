// A Telegram bot that answers voice messages, audio and video notes with their text.
//
//	BOT_TOKEN=123:ABC SADO_URL=http://localhost:7272 SADO_API_KEY=... go run ./examples/telegram-bot
//
// Long polling, standard library only; in a real bot use your framework and call telegram.Transcriber.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"log"
	"net/http"
	"net/url"
	"os"
	"strconv"
	"time"

	"github.com/Javohir-A/sado"
	"github.com/Javohir-A/sado/telegram"
)

type update struct {
	UpdateID int64           `json:"update_id"`
	Message  json.RawMessage `json:"message"`
}

type chatMsg struct {
	MessageID int64 `json:"message_id"`
	Chat      struct {
		ID int64 `json:"id"`
	} `json:"chat"`
}

func main() {
	token := os.Getenv("BOT_TOKEN")
	if token == "" {
		log.Fatal("set BOT_TOKEN")
	}
	api := "https://api.telegram.org/bot" + token
	tr := telegram.New(sado.NewFromEnv(), token)
	var offset int64
	for {
		var r struct {
			OK     bool     `json:"ok"`
			Result []update `json:"result"`
		}
		resp, err := http.Get(api + "/getUpdates?timeout=50&offset=" + strconv.FormatInt(offset, 10))
		if err == nil {
			err = json.NewDecoder(resp.Body).Decode(&r)
			resp.Body.Close()
		}
		if err != nil {
			log.Print("getUpdates failed; retrying")
			time.Sleep(3 * time.Second)
			continue
		}
		for _, u := range r.Result {
			offset = u.UpdateID + 1
			if len(u.Message) == 0 {
				continue
			}
			var m chatMsg
			_ = json.Unmarshal(u.Message, &m)
			go func(raw json.RawMessage, m chatMsg) {
				ctx, cancel := context.WithTimeout(context.Background(), 10*time.Minute)
				defer cancel()
				res, err := tr.TranscribeMessage(ctx, raw)
				if errors.Is(err, telegram.ErrNoAudio) {
					return
				}
				text := ""
				if err != nil {
					text = "⚠️ " + err.Error()
				} else if res.Text == "" {
					text = "(no speech)"
				} else {
					text = res.Text
				}
				// a Telegram message holds at most 4096 characters
				for r := []rune(text); len(r) > 0; {
					n := min(len(r), 4000)
					_, _ = http.PostForm(api+"/sendMessage", url.Values{
						"chat_id":             {strconv.FormatInt(m.Chat.ID, 10)},
						"reply_to_message_id": {strconv.FormatInt(m.MessageID, 10)},
						"text":                {string(r[:n])},
					})
					r = r[n:]
				}
			}(u.Message, m)
		}
	}
}
