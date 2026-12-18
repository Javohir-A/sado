---
name: sado
description: Add speech-to-text to this project with a self-hosted Sado server (Uzbek, Russian, English and 70+ languages, offline). Use when the project must turn voice messages, uploads, call or meeting recordings, video sound or live microphone audio into text or subtitles, or when a Telegram bot should understand voice messages.
---

# Speech-to-text with Sado

Sado is a self-hosted speech-to-text server: HTTP for files, WebSocket for live audio, a Go SDK
(`github.com/Javohir-A/sado`), a Telegram helper and MCP tools. Full contract: https://github.com/Javohir-A/sado/blob/main/docs/api.md

## Steps

1. **Server.** Ask the user for their Sado URL and API key. If they have none, run one:
   `docker run -d --name sado -p 7272:7272 -v sado-models:/models -e SADO_API_KEYS=dev-key ghcr.io/javohir-a/sado`
   In a compose project, add a `sado` service with image `ghcr.io/javohir-a/sado:latest`, env `SADO_LANGS` and
   `SADO_API_KEYS`, and a volume on `/models`; the app reaches it at `http://sado:7272`.
2. **Config.** The app reads `SADO_URL` and `SADO_API_KEY` from its config or env. Never hard-code the key, and
   never ship it to a browser unless it is a separate browser key.
3. **Code.** Pick the call:
   - Go file or upload: `sado.NewFromEnv().TranscribeFile(ctx, path)` or `TranscribeBytes(ctx, b, "voice.ogg")`.
   - Audio at a URL: `TranscribeURL(ctx, url)`.
   - Subtitles: `res.SRT()` / `res.VTT()`.
   - Live audio: `c.Stream(ctx, sado.Lang("uz"))`, write 16 kHz mono PCM16, show the `sentence` texts plus the
     latest `partial`, and `Close()` for the final text.
   - Telegram: `telegram.New(client, botToken).TranscribeMessage(ctx, update.Message)`; `telegram.ErrNoAudio`
     means a text message.
   - Other languages: `POST {SADO_URL}/v1/transcribe` with `Authorization: Bearer <key>` and multipart field
     `file` (or raw body, or JSON `{"url": ...}`). The answer JSON has `text`, `language`, `duration`,
     `segments`, `words`.
   - Browser microphone: WebSocket `{SADO_URL}/v1/stream?encoding=webm&token=<browser key>`; send MediaRecorder
     chunks and `{"type":"end"}` at the end.
4. **Language.** Leave it on auto unless the product knows it. `uz` gives Latin, `uz-cyrl` Cyrillic, `uz-mix`
   Uzbek in Latin with Russian in Cyrillic (the default for detected Uzbek); also `ru`, `en`, `de`, ...
5. **Errors.**
   - `*sado.Error` has `StatusCode` and `Code`, for example `unknown_language`, `language_not_installed`,
     `unreadable_audio`, `busy` or `unauthorized`.
   - Show user errors (bad audio, wrong language) to the user.
   - Retry `busy` later.
   - Never fall back to a cloud speech API.
6. **Verify.** Transcribe a real recording end to end: a voice message from the project, `say -o t.aiff "..."`
   on macOS, or `espeak-ng -w t.wav "..."`. Check that the text comes back before you report the work as done.

Send any audio format as is. The server decodes it with ffmpeg, so do not convert it first.
