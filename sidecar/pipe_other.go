//go:build !windows

package main

import (
	"errors"
	"net"
)

// listenPipe is Windows-only on purpose. The spec asks for a named pipe on
// Windows and a Unix socket elsewhere; the socket is not built yet, so this
// refuses rather than pretending.
func listenPipe(name string) (net.Conn, error) {
	return nil, errors.New("the named-pipe transport is Windows-only; run the sidecar over stdin/stdout")
}
