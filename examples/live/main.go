// Live speech-to-text: 16 kHz mono PCM16 on stdin, text on the terminal as you speak.
//
//	# macOS microphone
//	ffmpeg -loglevel error -f avfoundation -i ":0" -ac 1 -ar 16000 -f s16le - | go run ./examples/live
//	# Linux (PulseAudio / PipeWire)
//	ffmpeg -loglevel error -f pulse -i default -ac 1 -ar 16000 -f s16le - | go run ./examples/live
//	# a file, as if it were live
//	ffmpeg -loglevel error -re -i talk.mp3 -ac 1 -ar 16000 -f s16le - | go run ./examples/live
//
// Ctrl+C (or the end of the input) stops and prints the final text.
package main

import (
	"context"
	"fmt"
	"io"
	"log"
	"os"
	"os/signal"

	"github.com/Javohir-A/sado"
)

func main() {
	var opts []sado.Option
	if len(os.Args) > 1 {
		opts = append(opts, sado.Lang(os.Args[1]))
	}
	c := sado.NewFromEnv()
	s, err := c.Stream(context.Background(), append(opts, sado.WithEncoding(sado.PCM16))...)
	if err != nil {
		log.Fatal(err)
	}
	// microphone -> server
	go func() {
		_, _ = io.Copy(s, os.Stdin)
	}()
	stop := make(chan os.Signal, 1)
	signal.Notify(stop, os.Interrupt)
	go func() {
		<-stop
		os.Stdin.Close()
		final, err := s.Close()
		fmt.Fprint(os.Stderr, "\r\033[2K")
		if err != nil {
			log.Fatal(err)
		}
		fmt.Println("\n--- final ---\n" + final)
		os.Exit(0)
	}()
	// server -> terminal: final sentences stay, the open one is redrawn
	for e := range s.Events() {
		switch e.Type {
		case "language":
			fmt.Fprintf(os.Stderr, "[%s]\n", e.Name)
		case "partial":
			fmt.Fprintf(os.Stderr, "\r\033[2K\033[2m%s\033[0m", e.Text)
		case "sentence":
			fmt.Fprintf(os.Stderr, "\r\033[2K")
			fmt.Println(e.Text)
		case "final":
			fmt.Fprint(os.Stderr, "\r\033[2K")
			fmt.Println("\n--- final ---\n" + e.Text)
		case "error":
			log.Fatalf("%s: %s", e.Code, e.Message)
		}
	}
}
