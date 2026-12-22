package api

import (
	"os"
	"path/filepath"
	"testing"
)

func TestHardwareParsing(t *testing.T) {
	a, okA := parseCPUTimes("cpu  100 0 100 700 100 0 0 0 50 0\ncpu0 1 1 1 1\n")
	b, okB := parseCPUTimes("cpu  150 0 150 850 150 0 0 0 80 0\n")
	if !okA || !okB || a.total != 1000 || a.busy != 200 {
		t.Fatalf("cpu times = %+v %v, %+v %v", a, okA, b, okB)
	}
	if got := cpuUsageBetween(a, b); got != 33.3 {
		t.Errorf("usage = %v, want 33.3", got)
	}
	if got := cpuUsageBetween(b, a); got != nil {
		t.Errorf("counters going back must give no value, got %v", got)
	}
	if _, ok := parseCPUTimes("intr 1 2 3 4 5"); ok {
		t.Error("a line without cpu counters was accepted")
	}

	used, total, ok := parseMemInfo("MemTotal:       1000 kB\nMemFree: 100 kB\nMemAvailable:    400 kB\n")
	if !ok || total != 1000*1024 || used != 600*1024 {
		t.Errorf("memory = %d/%d %v", used, total, ok)
	}
	if _, _, ok = parseMemInfo("MemTotal: 1000 kB\n"); ok {
		t.Error("memory without MemAvailable was accepted")
	}

	dir := t.TempDir()
	if got := hottestZone(filepath.Join(dir, "zone*")); got != nil {
		t.Errorf("temperature without sensor = %v", got)
	}
	for name, value := range map[string]string{"zone0": "41500\n", "zone1": "-274000\n", "zone2": "55250\n"} {
		if err := os.WriteFile(filepath.Join(dir, name), []byte(value), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	if got := hottestZone(filepath.Join(dir, "zone*")); got != 55.3 {
		t.Errorf("temperature = %v, want 55.3", got)
	}
}
