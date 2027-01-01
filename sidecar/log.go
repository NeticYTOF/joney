package main

import (
	"fmt"
	"os"
	"strings"

	waLog "go.mau.fi/whatsmeow/util/log"
)

// sidecarLog is whatsmeow's logger, writing to stderr.
//
// whatsmeow ships waLog.Stdout and it writes to stdout - which is the frame channel
// whenever the transport is stdio, so one log line there would corrupt the stream. stderr
// is the only safe place, and the daemon forwards it into its own log file.
//
// WARN by default: whatsmeow at INFO is a running commentary on every key exchange, and
// this sidecar exists to be small. JONEY_SIDECAR_LOG=DEBUG raises it when somebody is
// chasing a pairing.
type sidecarLog struct {
	tag   string
	level int
}

var sidecarLevels = map[string]int{"DEBUG": 0, "INFO": 1, "WARN": 2, "ERROR": 3}

func newLog(tag string) waLog.Logger {
	level := 2
	if set := strings.ToUpper(strings.TrimSpace(os.Getenv("JONEY_SIDECAR_LOG"))); set != "" {
		if n, ok := sidecarLevels[set]; ok {
			level = n
		}
	}
	return sidecarLog{tag: tag, level: level}
}

func (l sidecarLog) write(at int, name, msg string, args ...any) {
	if at < l.level {
		return
	}
	fmt.Fprintf(os.Stderr, "%s [%s] %s\n", name, l.tag, fmt.Sprintf(msg, args...))
}

func (l sidecarLog) Errorf(msg string, args ...any) { l.write(3, "ERROR", msg, args...) }
func (l sidecarLog) Warnf(msg string, args ...any)  { l.write(2, "WARN", msg, args...) }
func (l sidecarLog) Infof(msg string, args ...any)  { l.write(1, "INFO", msg, args...) }
func (l sidecarLog) Debugf(msg string, args ...any) { l.write(0, "DEBUG", msg, args...) }

func (l sidecarLog) Sub(module string) waLog.Logger {
	return sidecarLog{tag: l.tag + "/" + module, level: l.level}
}
