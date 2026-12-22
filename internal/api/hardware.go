package api

import (
	"math"
	"net/http"
	"os"
	"path/filepath"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"time"
)

// cpuTimes are cumulative kernel counters: usage is the difference between two samples.
type cpuTimes struct{ busy, total uint64 }

var cpuSample struct {
	sync.Mutex
	at    time.Time
	last  cpuTimes
	usage any
}

// parseCPUTimes reads the summary line of /proc/stat.
func parseCPUTimes(stat string) (cpuTimes, bool) {
	line, _, _ := strings.Cut(stat, "\n")
	fields := strings.Fields(line)
	if len(fields) < 5 || fields[0] != "cpu" {
		return cpuTimes{}, false
	}
	var t cpuTimes
	for i, field := range fields[1:] {
		if i >= 8 { // guest time is already counted in user time
			break
		}
		value, err := strconv.ParseUint(field, 10, 64)
		if err != nil {
			return cpuTimes{}, false
		}
		t.total += value
		if i != 3 && i != 4 { // idle, iowait
			t.busy += value
		}
	}
	return t, true
}

func cpuUsageBetween(a, b cpuTimes) any {
	if b.total <= a.total || b.busy < a.busy {
		return nil
	}
	return round1(float64(b.busy-a.busy) / float64(b.total-a.total) * 100)
}

func round1(value float64) float64 { return math.Round(value*10) / 10 }

// cpuUsage returns the processor load of the machine, or nil when the system does not expose it.
func cpuUsage() any {
	read := func() (cpuTimes, bool) {
		raw, err := os.ReadFile("/proc/stat")
		if err != nil {
			return cpuTimes{}, false
		}
		return parseCPUTimes(string(raw))
	}
	cpuSample.Lock()
	defer cpuSample.Unlock()
	// Several open dashboards share one measure.
	if time.Since(cpuSample.at) < time.Second {
		return cpuSample.usage
	}
	previous := cpuSample.last
	if time.Since(cpuSample.at) > time.Minute {
		var ok bool
		if previous, ok = read(); !ok {
			return nil
		}
		time.Sleep(100 * time.Millisecond)
	}
	current, ok := read()
	if !ok {
		return nil
	}
	cpuSample.at, cpuSample.last, cpuSample.usage = time.Now(), current, cpuUsageBetween(previous, current)
	return cpuSample.usage
}

// parseMemInfo returns the used and total bytes of /proc/meminfo.
func parseMemInfo(info string) (used, total uint64, ok bool) {
	values := map[string]uint64{}
	for _, line := range strings.Split(info, "\n") {
		name, rest, found := strings.Cut(line, ":")
		if fields := strings.Fields(rest); found && len(fields) > 0 {
			if value, err := strconv.ParseUint(fields[0], 10, 64); err == nil {
				values[name] = value * 1024
			}
		}
	}
	total, available := values["MemTotal"], values["MemAvailable"]
	if total == 0 || available == 0 || available > total {
		return 0, 0, false
	}
	return total - available, total, true
}

func readNumber(path string) (uint64, bool) {
	raw, err := os.ReadFile(path)
	if err != nil {
		return 0, false
	}
	value, err := strconv.ParseUint(strings.TrimSpace(string(raw)), 10, 64)
	return value, err == nil
}

// machineMemory prefers the container limit, the only memory JellyTrack can really use.
func machineMemory() (used, total uint64, ok bool) {
	raw, err := os.ReadFile("/proc/meminfo")
	if err != nil {
		return 0, 0, false
	}
	used, total, ok = parseMemInfo(string(raw))
	limit, limited := readNumber("/sys/fs/cgroup/memory.max") // "max" (no limit) is not a number
	current, known := readNumber("/sys/fs/cgroup/memory.current")
	if limited && known && limit > 0 && (!ok || limit < total) {
		return current, limit, true
	}
	return used, total, ok
}

// hottestZone returns the highest plausible sensor value in degrees Celsius.
func hottestZone(pattern string) any {
	paths, _ := filepath.Glob(pattern)
	var highest uint64
	for _, path := range paths {
		if value, ok := readNumber(path); ok && value < 150000 {
			highest = max(highest, value)
		}
	}
	if highest == 0 {
		return nil
	}
	return round1(float64(highest) / 1000)
}

// hardware reports measured values only: null means the system does not expose them.
func (h *Handler) hardware(w http.ResponseWriter, r *http.Request) {
	var mem runtime.MemStats
	runtime.ReadMemStats(&mem)
	const mib, gib = 1024 * 1024, 1024 * 1024 * 1024
	memory := map[string]any{
		"allocMb":      float64(mem.Alloc) / mib,
		"sysMb":        float64(mem.Sys) / mib,
		"totalAllocMb": float64(mem.TotalAlloc) / mib,
		"usagePercent": nil,
		"usedGb":       nil,
		"totalGb":      nil,
	}
	if used, total, ok := machineMemory(); ok {
		memory["usedGb"] = float64(used) / gib
		memory["totalGb"] = float64(total) / gib
		memory["usagePercent"] = round1(float64(used) / float64(total) * 100)
	}
	jsonResponse(w, 200, map[string]any{
		"cpu":         map[string]any{"usagePercent": cpuUsage(), "cores": runtime.NumCPU()},
		"memory":      memory,
		"temperature": map[string]any{"main": hottestZone("/sys/class/thermal/thermal_zone*/temp")},
		"runtime":     map[string]any{"goroutines": runtime.NumGoroutine(), "goos": runtime.GOOS, "arch": runtime.GOARCH},
	})
}
