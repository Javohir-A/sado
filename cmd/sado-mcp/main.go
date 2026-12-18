// sado-mcp is an MCP server (stdio) that gives AI agents speech-to-text through a Sado server.
//
//	go install github.com/Javohir-A/sado/cmd/sado-mcp@latest
//	claude mcp add sado -e SADO_URL=http://localhost:7272 -e SADO_API_KEY=... -- sado-mcp
//
// Tools: transcribe_file (a local audio/video file), transcribe_url (the server downloads it), list_languages.
package main

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/Javohir-A/sado"
)

var protocols = []string{"2025-06-18", "2025-03-26", "2024-11-05"}

type request struct {
	JSONRPC string          `json:"jsonrpc"`
	ID      json.RawMessage `json:"id,omitempty"`
	Method  string          `json:"method"`
	Params  json.RawMessage `json:"params,omitempty"`
}

type rpcError struct {
	Code    int    `json:"code"`
	Message string `json:"message"`
}

type response struct {
	JSONRPC string          `json:"jsonrpc"`
	ID      json.RawMessage `json:"id"`
	Result  any             `json:"result,omitempty"`
	Error   *rpcError       `json:"error,omitempty"`
}

func schema(props map[string]any, required ...string) map[string]any {
	s := map[string]any{"type": "object", "properties": props, "additionalProperties": false}
	if len(required) > 0 {
		s["required"] = required
	}
	return s
}

var langProp = map[string]any{
	"type":        "string",
	"description": `Language: "auto" (default), "uz" (Uzbek Latin), "uz-cyrl", "uz-mix" (Uzbek Latin with Russian in Cyrillic), "ru", "en", "de", ... list_languages shows what the server has.`,
}
var formatProp = map[string]any{
	"type":        "string",
	"enum":        []string{"text", "json", "srt", "vtt"},
	"description": "Output: text (default), json (language, segments and word timings), srt or vtt subtitles.",
}

var tools = []map[string]any{
	{
		"name":        "transcribe_file",
		"description": "Transcribe speech in a local audio or video file (ogg/oga voice messages, mp3, m4a, wav, webm, mp4, ...) to text. Uzbek, Russian, English and more; the language is detected automatically.",
		"inputSchema": schema(map[string]any{
			"path":     map[string]any{"type": "string", "description": "Path of the file on this machine."},
			"language": langProp,
			"format":   formatProp,
		}, "path"),
		"annotations": map[string]any{"readOnlyHint": true, "openWorldHint": false},
	},
	{
		"name":        "transcribe_url",
		"description": "Transcribe speech in an audio or video file at a public http(s) URL; the Sado server downloads it.",
		"inputSchema": schema(map[string]any{
			"url":      map[string]any{"type": "string", "description": "http(s) URL of the audio or video file."},
			"language": langProp,
			"format":   formatProp,
		}, "url"),
		"annotations": map[string]any{"readOnlyHint": true, "openWorldHint": true},
	},
	{
		"name":        "list_languages",
		"description": "List the languages the Sado server can transcribe now, and the ones it could install.",
		"inputSchema": schema(map[string]any{}),
		"annotations": map[string]any{"readOnlyHint": true, "openWorldHint": false},
	},
}

func main() {
	if len(os.Args) > 1 && (os.Args[1] == "-h" || os.Args[1] == "--help" || os.Args[1] == "help") {
		fmt.Println("sado-mcp: MCP server (stdio) for speech-to-text with a Sado server.\nEnvironment: SADO_URL (default http://localhost:7272), SADO_API_KEY.")
		return
	}
	if len(os.Args) > 1 && os.Args[1] == "version" {
		fmt.Println("sado-mcp", sado.Version)
		return
	}
	c := sado.NewFromEnv()
	in := bufio.NewReaderSize(os.Stdin, 1<<20)
	out := json.NewEncoder(os.Stdout)
	for {
		line, err := in.ReadBytes('\n')
		if len(strings.TrimSpace(string(line))) > 0 {
			if r := handle(c, line); r != nil {
				_ = out.Encode(r)
			}
		}
		if err != nil {
			if !errors.Is(err, io.EOF) {
				fmt.Fprintln(os.Stderr, "sado-mcp:", err)
			}
			return
		}
	}
}

func handle(c *sado.Client, line []byte) *response {
	var req request
	if err := json.Unmarshal(line, &req); err != nil {
		return &response{JSONRPC: "2.0", ID: json.RawMessage("null"), Error: &rpcError{-32700, "parse error"}}
	}
	if len(req.ID) == 0 { // a notification
		return nil
	}
	ok := func(v any) *response { return &response{JSONRPC: "2.0", ID: req.ID, Result: v} }
	switch req.Method {
	case "initialize":
		var p struct {
			ProtocolVersion string `json:"protocolVersion"`
		}
		_ = json.Unmarshal(req.Params, &p)
		version := protocols[0]
		for _, v := range protocols {
			if v == p.ProtocolVersion {
				version = v
			}
		}
		return ok(map[string]any{
			"protocolVersion": version,
			"capabilities":    map[string]any{"tools": map[string]any{}},
			"serverInfo":      map[string]any{"name": "sado", "version": sado.Version},
			"instructions":    "Speech-to-text through a self-hosted Sado server. Use transcribe_file for voice messages, call recordings and video sound on this machine.",
		})
	case "ping":
		return ok(map[string]any{})
	case "tools/list":
		return ok(map[string]any{"tools": tools})
	case "tools/call":
		var p struct {
			Name      string            `json:"name"`
			Arguments map[string]string `json:"arguments"`
		}
		if err := json.Unmarshal(req.Params, &p); err != nil {
			return &response{JSONRPC: "2.0", ID: req.ID, Error: &rpcError{-32602, "bad arguments: " + err.Error()}}
		}
		text, err := call(c, p.Name, p.Arguments)
		if err != nil {
			return ok(map[string]any{"content": []map[string]any{{"type": "text", "text": err.Error()}}, "isError": true})
		}
		return ok(map[string]any{"content": []map[string]any{{"type": "text", "text": text}}})
	}
	return &response{JSONRPC: "2.0", ID: req.ID, Error: &rpcError{-32601, "method not found: " + req.Method}}
}

func call(c *sado.Client, name string, a map[string]string) (string, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Minute)
	defer cancel()
	var opts []sado.Option
	if l := strings.TrimSpace(a["language"]); l != "" {
		opts = append(opts, sado.Lang(l))
	}
	var res *sado.Result
	var err error
	switch name {
	case "transcribe_file":
		p := strings.TrimSpace(a["path"])
		if p == "" {
			return "", errors.New("path is required")
		}
		if strings.HasPrefix(p, "~/") {
			if home, e := os.UserHomeDir(); e == nil {
				p = filepath.Join(home, p[2:])
			}
		}
		if _, e := os.Stat(p); e != nil {
			return "", fmt.Errorf("cannot read the file %s: %v", p, errors.Unwrap(e))
		}
		res, err = c.TranscribeFile(ctx, p, opts...)
	case "transcribe_url":
		u := strings.TrimSpace(a["url"])
		if u == "" {
			return "", errors.New("url is required")
		}
		res, err = c.TranscribeURL(ctx, u, opts...)
	case "list_languages":
		l, err := c.Languages(ctx)
		if err != nil {
			return "", explain(err)
		}
		var b strings.Builder
		b.WriteString("Installed (use as language):\n")
		for _, x := range l.Installed() {
			auto := ""
			if x.AutoDetect {
				auto = " (auto-detected)"
			}
			fmt.Fprintf(&b, "- %s: %s%s\n", x.Code, x.Name, auto)
		}
		var more []string
		for _, x := range l.Languages {
			if !x.Installed {
				more = append(more, x.Code)
			}
		}
		fmt.Fprintf(&b, "\nNot installed (the server admin can add them with `sado pull <code>`): %s\n", strings.Join(more, ", "))
		return b.String(), nil
	default:
		return "", fmt.Errorf("unknown tool %q", name)
	}
	if err != nil {
		return "", explain(err)
	}
	switch a["format"] {
	case "json":
		b, _ := json.MarshalIndent(res, "", " ")
		return string(b), nil
	case "srt":
		return res.SRT(), nil
	case "vtt":
		return res.VTT(), nil
	default:
		return res.Text, nil
	}
}

func explain(err error) error {
	var ne net.Error
	if !errors.As(err, &ne) {
		return err
	}
	return fmt.Errorf("%w (is the Sado server running at %s? set SADO_URL and SADO_API_KEY)", err, orDefault(os.Getenv("SADO_URL"), sado.DefaultURL))
}

func orDefault(s, d string) string {
	if s == "" {
		return d
	}
	return s
}
