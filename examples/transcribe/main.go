// Transcribe files with a Sado server.
//
//	SADO_URL=http://localhost:7272 SADO_API_KEY=... go run ./examples/transcribe voice.ogg [lang]
package main

import (
	"context"
	"fmt"
	"log"
	"os"
	"time"

	"github.com/Javohir-A/sado"
)

func main() {
	if len(os.Args) < 2 {
		log.Fatal("usage: transcribe FILE [lang]")
	}
	var opts []sado.Option
	if len(os.Args) > 2 {
		opts = append(opts, sado.Lang(os.Args[2]))
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Minute)
	defer cancel()

	c := sado.NewFromEnv()
	res, err := c.TranscribeFile(ctx, os.Args[1], opts...)
	if err != nil {
		log.Fatal(err)
	}
	fmt.Println(res.Text)
	fmt.Fprintf(os.Stderr, "%s, %.1f s of audio in %.2f s\n", res.LanguageName, res.Duration, res.ProcessingTime)
}
