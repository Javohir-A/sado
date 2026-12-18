# CLAUDE.md

Sado is a self-hosted speech-to-text server (Rust, on top of tinyasr) with a Go SDK, a Telegram helper and MCP
tools. This file is for AI agents in two situations:
- adding Sado to a project, read Part 1;
- changing this repository, read Part 2.

## Part 1: adding speech-to-text to a project with Sado

### 1. Run a server (or use the one the team has)

Ask the user for the URL and API key of their Sado server if they have one. Otherwise run one locally:

```bash
docker run -d --name sado -p 7272:7272 -v sado-models:/models -e SADO_API_KEYS=dev-key ghcr.io/javohir-a/sado
curl -s localhost:7272/healthz   # "ok" once the models are downloaded (first start: ~75 MB)
```

In a docker-compose project, add it as a service:

```yaml
  sado:
    image: ghcr.io/javohir-a/sado:latest
    environment:
      SADO_LANGS: uz,ru,en
      SADO_API_KEYS: ${SADO_API_KEY}
    volumes: [sado-models:/models]
```

The app reaches it at `http://sado:7272`. Keep `SADO_URL` and `SADO_API_KEY` in the app's config or env, never
in code.

### 2. Pick the call that fits

| The project needs | Use |
|---|---|
| a voice message, upload or recording to text | `POST /v1/transcribe`, or `client.TranscribeFile` / `TranscribeBytes` in Go |
| audio that is already at a URL (S3, CDN) | `TranscribeURL`, or a JSON `{"url": ...}` body; the server downloads it |
| subtitles | `res.SRT()` / `res.VTT()` in Go, or `format=srt` / `vtt` |
| text while someone speaks (dictation, calls, meetings) | WebSocket `/v1/stream`, or `client.Stream` in Go |
| a Telegram bot that understands voice messages | `github.com/Javohir-A/sado/telegram` |
| a browser recording the microphone | WebSocket with `encoding=webm`, see `examples/browser/index.html` |
| an AI agent that hears audio files | the MCP server `cmd/sado-mcp` |

### 3. Go

```go
import "github.com/Javohir-A/sado"

c := sado.NewFromEnv() // SADO_URL, SADO_API_KEY
res, err := c.TranscribeFile(ctx, path)            // or TranscribeBytes(ctx, b, "voice.ogg") / TranscribeURL(ctx, url)
if err != nil {
    var e *sado.Error
    if errors.As(err, &e) && e.Code == "unknown_language" { /* a user error */ }
    return err
}
use(res.Text, res.Language, res.Segments, res.Words)
```

- **Formats:** any format ffmpeg reads (ogg/oga, opus, mp3, m4a, wav, webm, mp4, ...). Do not convert audio
  before sending it.
- **Language:** leave it on auto unless the product knows it.
  - `sado.Lang("uz")` gives Uzbek in Latin; `"uz-cyrl"` gives Cyrillic.
  - `"uz-mix"` gives Uzbek in Latin with the Russian words in Cyrillic. Auto-detected Uzbek defaults to this.
  - Codes for other languages are in `docs/languages.md`.
- **Timeouts:** pass a `context` with a deadline. A file takes about 1/10 to 1/30 of its length to transcribe.
- **Retries:** a `503 busy` is retried by the SDK (twice). After that, `sado.IsRetryable(err)` says whether to
  queue and try later.
- **Streams:**
  - Write 16 kHz mono PCM16, or set `sado.WithEncoding` / `sado.SampleRate` to match what you have.
  - Show the `sentence` texts, then the latest `partial`.
  - `Close()` returns the final text.

### 4. Any other language

Use plain HTTP; the whole contract is in `docs/api.md`. Send multipart field `file`, a raw body, or JSON
`{"url": ...}` to `POST /v1/transcribe` with `Authorization: Bearer <key>`. The answer is JSON:
`text`, `language`, `duration`, `segments[{start,end,text}]`, `words[{text,start,end}]`. Errors are
`{"error":{"code","message"}}` with an HTTP status.

### 5. Check it works

Transcribe a real recording end to end before you call the integration done. Use a voice message from the
project, or make one with `say -o t.aiff "Hello world"` (macOS) or `espeak-ng -w t.wav "Hello world"`, and check
that the text comes back.

### Do not

- Do not call a cloud speech API "as a fallback" when Sado fails. Report the failure. Sado is chosen so audio
  stays private.
- Do not put the API key in frontend code unless it is a separate key meant for browsers.
- Do not send audio through ffmpeg yourself first. The server does that.

## Part 2: working on this repository

```
server/            Rust: the sado binary (server + CLI), GPL-3.0-or-later
  src/main.rs      CLI commands, env config
  src/http.rs      axum routes: /v1/transcribe, /v1/stream (WebSocket), /v1/languages, /healthz, /metrics, auth, CORS
  src/engine.rs    loaded models (shared Arc<Models>), language choice and auto-detection, files, live streams
  src/models.rs    models.json manifest, language codes and aliases, `sado pull` (download, git-blob SHA-1 check, gunzip)
  src/audio.rs     ffmpeg decoding, PCM and resampling, URL download with the private-network guard
  src/text.rs      Uzbek spelling fix, text joining, subtitle cues, SRT/VTT
  models.json      every tinyasr model: file, size, git sha1, languages (pinned to one tinyasr commit)
*.go               Go SDK (package sado), MIT
telegram/          Telegram helper
cmd/sado-mcp/      MCP server (stdio JSON-RPC, no dependencies)
examples/          transcribe, live, telegram-bot, browser
docs/              api.md (the contract), languages.md (generated from models.json)
```

- **Build and test:**
  - `cd server && cargo test --release && cargo build --release`.
  - At the root: `gofmt -l .`, `go vet ./...` and `go test ./...`.
- **End to end:**
  1. Run `sado pull` with `SADO_MODELS=/tmp/m`.
  2. Run `sado serve`.
  3. Run `SADO_TEST_URL=http://127.0.0.1:7272 SADO_TEST_AUDIO=speech.wav go test -run Live -v .`. It covers the
     file API, a PCM stream and an ogg stream.
- **The API contract is `docs/api.md`.** Change the server, the Go SDK and that file together. Error codes are
  part of the contract.
- **Updating models:**
  1. Point `models.json` at a new tinyasr commit, with sizes and git sha1 from
     `https://api.github.com/repos/dkaraush/tinyasr/contents/models?ref=<commit>`.
  2. Regenerate `docs/languages.md`.
- **Licenses:** keep the Go side free of the Rust code (it only speaks HTTP), so the SDK stays MIT.
