//go:build windows

package main

import (
	"fmt"
	"net"

	"github.com/Microsoft/go-winio"
)

// listenPipe waits for the one connection the backend makes.
//
// A named pipe is the spec's transport on Windows, and it is the right one: the
// frames stay out of the process's own stdout, so a log line can never be
// mistaken for a frame.
func listenPipe(name string) (net.Conn, error) {
	path := `\\.\pipe\` + name
	listener, err := winio.ListenPipe(path, nil)
	if err != nil {
		return nil, fmt.Errorf("listen on %s: %w", path, err)
	}
	defer listener.Close()
	conn, err := listener.Accept()
	if err != nil {
		return nil, fmt.Errorf("accept on %s: %w", path, err)
	}
	return conn, nil
}
