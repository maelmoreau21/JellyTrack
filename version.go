// Package jellytrack exposes the release number shared by the binary, the
// interface and the Docker image tags.
package jellytrack

import (
	_ "embed"
	"strings"
)

//go:embed VERSION
var version string

// Version is the content of the VERSION file at build time.
func Version() string { return strings.TrimSpace(version) }
