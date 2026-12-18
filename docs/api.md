# HTTP and WebSocket API

Base URL: wherever you run the server, `http://localhost:7272` by default.

## Authentication

When `SADO_API_KEYS` is set, every endpoint except `/` and `/healthz` needs one of the keys:

```
Authorization: Bearer <key>
X-API-Key: <key>            (the same, for clients that cannot set Authorization)
?token=<key>                (query parameter, for browser WebSockets, which cannot set headers)
```

Without a key the answer is `401 {"error":{"code":"unauthorized",...}}`.

## Errors

Every error is JSON with an HTTP status and a stable `code`:

```json
{"error": {"code": "language_not_installed", "message": "de is not installed on this server; add it to SADO_LANGS or run: sado pull fr-de"}}
```

| Status | Code | Meaning |
|---|---|---|
| 400 | `no_audio` | no file, body or url in the request |
| 400 | `unreadable_audio` | ffmpeg could not read the audio |
| 400 | `empty_audio` | the audio is shorter than 0.1 s |
| 400 | `unknown_language` | no model has this language |
| 400 | `language_not_installed` | a model has it, but it is not on this server |
| 400 | `languages_in_different_models` | `lang=ru,de`: languages of one model only |
| 400 | `bad_format`, `bad_parameter`, `bad_uz_variant`, `bad_encoding`, `bad_sample_rate`, `bad_json`, `bad_multipart` | a parameter is wrong |
| 400 | `bad_url`, `url_failed`, `url_not_allowed` | the `url` is not http(s), failed, or points into a private network |
| 401 | `unauthorized` | missing or wrong API key |
| 413 | `too_large` | larger than `SADO_MAX_UPLOAD_MB` |
| 503 | `busy` | every slot was taken for `SADO_QUEUE_TIMEOUT` seconds: retry later |
| 503 | `too_many_streams` | `SADO_MAX_STREAMS` live streams are open |
| 500 | `internal` | a bug or a missing model file: see the server log |

`503` is worth retrying with a backoff; the Go SDK does it for you.

## POST /v1/transcribe

Transcribes a whole recording: any format ffmpeg reads (ogg/oga voice messages, opus, mp3, m4a, aac, wav, flac,
webm, mp4, mov, ...; video files give their sound). Three ways to send it:

```bash
# 1. multipart/form-data, field "file" (other fields may carry the parameters)
curl -H "Authorization: Bearer $KEY" -F file=@voice.ogg -F lang=uz http://localhost:7272/v1/transcribe

# 2. the raw bytes as the body
curl -H "Authorization: Bearer $KEY" -H "Content-Type: audio/ogg" --data-binary @voice.ogg \
  "http://localhost:7272/v1/transcribe?lang=uz&format=text"

# 3. a URL the server downloads (JSON body)
curl -H "Authorization: Bearer $KEY" -H "Content-Type: application/json" \
  -d '{"url": "https://example.com/talk.mp3", "format": "srt"}' http://localhost:7272/v1/transcribe
```

Parameters (query string, multipart fields or JSON keys):

| Name | Default | |
|---|---|---|
| `lang` | `auto` | `auto` detects among the server's `SADO_LANGS`. Or a code: `uz` (Latin), `uz-cyrl`, `uz-mix` (Uzbek in Latin with Russian words in Cyrillic), `ru`, `en`, `de`, ... Several languages of one model, `ru,en`, let the recognizer pick per sentence (slower). See [languages.md](languages.md). |
| `format` | `json` | `json`, `text`, `srt` or `vtt` |
| `uz` | server's `SADO_UZ` (`uz-mix`) | how auto-detected Uzbek is written: `uz-mix`, `uz`, `uz-cyrl` |
| `apostrophe` | plain `'` | `official`: Uzbek oʻ gʻ with U+02BB and ʼ |
| `beam` | `4` | 1 (fastest) to 8 (slowest): accuracy against speed |
| `paragraphs` | `true` | `false`: the text on one line |
| `words` | `true` | `false`: leave word timings out of the JSON |
| `url` | | download the audio from here (http/https; private networks are refused unless `SADO_ALLOW_PRIVATE_URLS=true`) |

Answer (`format=json`):

```json
{
  "text": "Assalomu alaykum. Bugun yig'ilish soat uchda bo'ladi.",
  "language": "uz-Latin-Russian",
  "language_name": "Uzbek + Russian (Uzbek in Latin, Russian in Cyrillic)",
  "duration": 4.86,
  "processing_time": 0.21,
  "segments": [{"start": 0.12, "end": 4.7, "text": "Assalomu alaykum. Bugun yig'ilish soat uchda bo'ladi."}],
  "words": [{"text": "Assalomu", "start": 0.12, "end": 0.61}, {"text": "alaykum.", "start": 0.66, "end": 1.2}]
}
```

- `text` has paragraphs separated by a blank line (unless `paragraphs=false`).
- `segments` are subtitle-sized lines (up to ~84 characters or 6 s), the same lines `srt` and `vtt` use.
- Times are seconds from the start of the audio.

`format=text` answers `text/plain`, `srt` answers `application/x-subrip`, `vtt` answers `text/vtt`.

The request waits while the file is transcribed (roughly 1/10 to 1/30 of the audio's length on a modern CPU).
Set client timeouts accordingly for long recordings.

## GET /v1/stream (WebSocket)

Live recognition: send audio as it is recorded and get the text while the person speaks.

```
ws://localhost:7272/v1/stream?lang=auto&encoding=pcm_s16le&sample_rate=16000
```

Query parameters: `lang`, `uz`, `apostrophe`, `beam` as above, and:

| Name | Default | |
|---|---|---|
| `encoding` | `pcm_s16le` | `pcm_s16le` (16-bit little-endian), `pcm_f32le` (32-bit float), or a container stream: `webm` (browser MediaRecorder, opus), `ogg`, `mp3`, ... which the server decodes with ffmpeg |
| `sample_rate` | `16000` | the rate of PCM audio (8000 to 192000; resampled to 16 kHz) |

Client to server:
- **binary** messages: audio, mono, in any chunk size (100 ms chunks work well);
- **text** `{"type":"end"}`: no more audio. The server finishes, sends `final` and closes.

Server to client, one JSON text message each:

| `type` | Fields | |
|---|---|---|
| `ready` | `sample_rate` | the stream is accepted |
| `language` | `language`, `languages`, `name` | the language chosen (with `auto`: after ~1.5 s of speech) |
| `partial` | `text` | the words not final yet; each `partial` replaces the previous one |
| `sentence` | `text`, `start`, `end` | a sentence became final; the partial is empty after it |
| `eou` | `p` | a pause: how sure the model is (0 to 1) that the speaker has finished a turn |
| `final` | `text`, `duration` | everything, after `end`; then the server closes |
| `error` | `code`, `message` | the stream failed |

What to show: the `sentence` texts so far, then the latest `partial`.

```
→ {"type":"ready","sample_rate":16000}
→ {"type":"language","language":"uz-Latin-Russian","languages":["uz-Latin-Russian"],"name":"Uzbek + Russian ..."}
→ {"type":"partial","text":"Assalomu"}
→ {"type":"partial","text":"Assalomu alaykum bugun"}
→ {"type":"sentence","text":"Assalomu alaykum.","start":0.12,"end":1.2}
→ {"type":"partial","text":"Bugun yig'ilish"}
← {"type":"end"}
→ {"type":"sentence","text":"Bugun yig'ilish soat uchda bo'ladi.","start":1.5,"end":4.7}
→ {"type":"final","text":"Assalomu alaykum. Bugun yig'ilish soat uchda bo'ladi.","duration":4.86}
```

A stream lasts at most `SADO_MAX_STREAM_MINUTES`; at most `SADO_MAX_STREAMS` are open at once (`503 too_many_streams`).

## GET /v1/languages

```json
{
  "default": "auto",
  "auto_detect": ["uz-Latn", "ru", "en"],
  "uzbek_variant": "uz-Latin-Russian",
  "languages": [{"code": "de", "name": "German", "model": "fr-de", "installed": false, "auto_detect": false}],
  "models": [{"id": "uz", "languages": ["en", "uz-Latn", "uz-Latin-Russian", "uz-Cyrl"], "installed": true, "loaded": true, "download_mb": 34.2}]
}
```

## GET /healthz, GET /metrics, GET /

- `/healthz`: `200 ok` once the models are loaded. No key needed.
- `/metrics`: Prometheus counters and gauges (`sado_transcriptions_total`, `sado_audio_seconds_total`,
  `sado_processing_seconds_total`, `sado_jobs_running`, `sado_jobs_waiting`, `sado_streams_active`, ...).
- `/`: name, version and endpoints.
