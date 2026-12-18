# Sado

**Self-hosted speech-to-text for Uzbek, Russian, English and 70+ more languages.** One Docker container on your
own server: no GPU, no cloud, no per-minute bills, and the audio never leaves your machine. Files go in over
HTTP, live audio over WebSocket, and you get text with timings back. It ships with a Go SDK, a Telegram helper and
MCP tools for AI agents.

[O'zbekcha](README.uz.md) · [API](docs/api.md) · [Languages](docs/languages.md) · [For AI agents](CLAUDE.md)

```bash
docker run -d --name sado -p 7272:7272 -v sado-models:/models ghcr.io/javohir-a/sado
curl -F file=@voice.ogg http://localhost:7272/v1/transcribe
```

```json
{"text": "Assalomu alaykum. Ertaga soat o'nda uchrashamiz.", "language": "uz-Latin-Russian", "duration": 3.9, ...}
```

## Why Sado

- **Uzbek done right.** Uzbek is written in Latin (official spelling: oʻ gʻ sh ch), in Cyrillic, or in Latin with
  the Russian words in Cyrillic (`uz-mix`), the way people actually talk in Tashkent. It is detected automatically
  among Uzbek, Russian and English.
- **Fast on a plain CPU.** A 26-second Uzbek + Russian voice message takes 0.9 s on 4 cores (about 30x faster than
  real time). Live text appears while the person is still speaking.
- **Small.** About 35 MB per language model. The default Uzbek, Russian and English setup uses about 160 MB of RAM
  (400 MB at peak).
- **Private.** Recognition runs inside the container. Nothing is sent anywhere.
- **Accurate.** It is built on [tinyasr](https://github.com/dkaraush/tinyasr). Word error rate on FLEURS: Russian
  5.1%, English 7.8%, Uzbek 10.1%. See the
  [benchmark](https://dkaraush.github.io/tinyasr/benchmark.html) for every language.

## Run the server

```bash
# a key for your apps
KEY=$(docker run --rm ghcr.io/javohir-a/sado key)

docker run -d --name sado --restart unless-stopped \
  -p 7272:7272 -v sado-models:/models \
  -e SADO_API_KEYS=$KEY \
  ghcr.io/javohir-a/sado
```

- On first start the server downloads the models for `SADO_LANGS` (default `uz,ru,en`, about 75 MB) into the
  volume. Later starts take a second.
- `docker logs -f sado` shows progress.
- To use docker compose instead, copy [`.env.example`](.env.example) to `.env`, set the key, and run
  `docker compose up -d`.

### Languages

`uz`, `ru` and `en` come by default. You can add any of the [75 languages](docs/languages.md) in two ways:

```bash
# for good: languages to load and auto-detect among
docker run ... -e SADO_LANGS=uz,ru,en,tr,kk ghcr.io/javohir-a/sado

# right now, into the running server; usable at once with lang=de
docker exec sado sado pull de
```

- `auto` detects the language among `SADO_LANGS`.
- A request with an explicit `lang` can use any installed language.
- A model holds several languages, so pulling `de` also installs `fr`.

### Without Docker

You need Rust 1.85+ and ffmpeg:

```bash
cd server && cargo build --release
./target/release/sado pull            # uz, ru, en into ~/.local/share/sado/models
./target/release/sado serve           # http://0.0.0.0:7272
./target/release/sado voice.ogg       # or transcribe a file right here
```

Release builds for Linux (x86_64, arm64) and macOS (arm64) are on the
[releases page](https://github.com/Javohir-A/sado/releases).

## Use it from Go

```bash
go get github.com/Javohir-A/sado
```

```go
c := sado.New("http://localhost:7272", sado.WithAPIKey(os.Getenv("SADO_API_KEY")))
// or: c := sado.NewFromEnv()  // SADO_URL, SADO_API_KEY

// a file: voice message, call recording, video
res, err := c.TranscribeFile(ctx, "voice.ogg")              // auto language
res, err = c.TranscribeFile(ctx, "call.mp3", sado.Lang("ru"))
fmt.Println(res.Text, res.Language, res.Duration)
os.WriteFile("call.srt", []byte(res.SRT()), 0o644)        // subtitles from res.Segments

// bytes you already have, or a URL the server downloads
res, err = c.TranscribeBytes(ctx, audio, "voice.ogg")
res, err = c.TranscribeURL(ctx, "https://example.com/talk.mp3")
```

Live audio (dictation, calls, meetings):

```go
s, err := c.Stream(ctx, sado.Lang("uz"))       // 16 kHz mono PCM16 by default
go io.Copy(s, microphone)                       // or s.WritePCM16(samples)
for e := range s.Events() {
    switch e.Type {
    case "partial":  // the words not final yet: redraw them
    case "sentence": // a final sentence: keep it
    }
}
final, err := s.Close()                         // when the audio ends
```

- Errors are `*sado.Error`, with `StatusCode` and a stable `Code` such as `unknown_language`, `busy` or
  `unauthorized`.
- A busy or unreachable server is retried automatically, twice.
- More examples: [file](examples/transcribe), [live microphone](examples/live), [Telegram bot](examples/telegram-bot),
  [browser](examples/browser/index.html).

### Telegram voice messages

```go
tr := telegram.New(sado.NewFromEnv(), botToken)
res, err := tr.TranscribeMessage(ctx, update.Message)   // voice, audio, video note, video
if errors.Is(err, telegram.ErrNoAudio) { /* a text message */ }
```

The file goes from Telegram to your bot and on to Sado. The bot token stays with you.

### Other languages

The API is plain HTTP and JSON (see the [reference](docs/api.md)), so any language works. Python:

```python
r = requests.post("http://localhost:7272/v1/transcribe", headers={"Authorization": f"Bearer {key}"},
                  files={"file": open("voice.ogg", "rb")}, data={"lang": "auto"})
print(r.json()["text"])
```

## For AI agents

**MCP tools.** The tools are `transcribe_file`, `transcribe_url` and `list_languages`. Claude Code, Claude Desktop,
Cursor and any MCP client can use them:

```bash
go install github.com/Javohir-A/sado/cmd/sado-mcp@latest
claude mcp add sado -e SADO_URL=http://localhost:7272 -e SADO_API_KEY=$KEY -- sado-mcp
```

**Integrating Sado into a project with an AI agent.** [CLAUDE.md](CLAUDE.md) tells an agent how to add Sado to any
codebase. To give your agent a ready skill, copy [claude/skills/sado](claude/skills/sado/SKILL.md) into your
project's `.claude/skills/`.

## Configuration

Set these as environment variables of the server. Everything is optional; [`.env.example`](.env.example)
explains each one.

| Variable | Default | |
|---|---|---|
| `SADO_API_KEYS` | (open) | comma-separated keys; **set it** on anything reachable from a network |
| `SADO_LANGS` | `uz,ru,en` | languages to download, load and auto-detect among (codes or model ids) |
| `SADO_UZ` | `uz-mix` | how auto-detected Uzbek is written: `uz-mix`, `uz`, `uz-cyrl` |
| `SADO_THREADS` | min(4, cores) | CPU threads per transcription |
| `SADO_MAX_JOBS` | cores / threads | files transcribed at once (others wait in line) |
| `SADO_MAX_STREAMS` | 2 x cores | live streams at once |
| `SADO_MAX_UPLOAD_MB` | `500` | largest upload or download |
| `SADO_MAX_AUDIO_MINUTES` | `240` | longer files are cut |
| `SADO_MAX_STREAM_MINUTES` | `120` | longest live stream |
| `SADO_QUEUE_TIMEOUT` | `120` | seconds a file waits for a slot before `503 busy` |
| `SADO_ALLOW_PRIVATE_URLS` | `false` | let `url` downloads reach private networks |
| `SADO_CORS_ORIGIN` | `*` | `*`, one origin, or `off` |
| `SADO_ADDR` | `0.0.0.0:7272` | listen address |
| `SADO_MODELS` | `/models` (Docker) | model folder |
| `SADO_AUTO_PULL` | `true` | download missing models at start |
| `SADO_MODELS_URL` | tinyasr on GitHub | a mirror of the model files |

**Sizing.**
- **RAM:** plan 512 MB for the defaults, plus about 50 MB per extra model.
- **CPU:** one transcription uses up to `SADO_THREADS` cores. A live stream needs a fraction of a core.
- **Watching load:** `/metrics` shows how busy the server is (Prometheus format).

## Security

- **API keys.** Set `SADO_API_KEYS`. Without it, anyone who can reach the port can use it, and the server warns
  at start.
- **TLS.** Put TLS in front with your reverse proxy (Caddy, nginx, Traefik). WebSockets need the `Upgrade`
  headers passed through.
- **Browsers.** A browser cannot set headers on a WebSocket, so it sends the key as `?token=`. Anyone using that
  page can see the key. Give browsers their own key, or proxy through your backend.
- **Downloads by `url`.** These cannot reach private or local networks (localhost, 10.x, 192.168.x, cloud
  metadata) unless `SADO_ALLOW_PRIVATE_URLS=true`.
- **Container.** It runs as an unprivileged user, and uploads are deleted as soon as they are read.

## License

- **Server (`server/`):** [GPL-3.0-or-later](server/LICENSE), because it is built on
  [tinyasr](https://github.com/dkaraush/tinyasr), which is GPL.
  - Running it as a service for your apps puts no obligation on your apps. They only talk to it over HTTP.
  - If you hand the server itself (binary or image) to others, give them its source as well: this repository.
- **Go SDK, Telegram helper, MCP server, examples and docs:** [MIT](LICENSE). Use them in closed-source projects
  freely.
- **Models:** downloaded from tinyasr, and GPL-3.0-or-later.
  - They were trained mainly on [YODAS](https://huggingface.co/datasets/espnet/yodas3) (CC BY 3.0).
  - The Uzbek model was trained in collaboration with [kotib.ai](https://kotib.ai/).
  - Voice activity detection: [Silero VAD](https://github.com/snakers4/silero-vad) (MIT).

© 2026 Javohir Abdusamatov.
