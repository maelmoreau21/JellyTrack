package config

import (
	"os"
	"time"
	_ "time/tzdata" // The distroless image has no zone database of its own.
)

// Location is the zone (TZ) used for charts, calendar days and planned tasks.
// Timestamps stay stored and exchanged in UTC.
func Location() *time.Location {
	if location, err := time.LoadLocation(os.Getenv("TZ")); err == nil {
		return location
	}
	return time.UTC
}
