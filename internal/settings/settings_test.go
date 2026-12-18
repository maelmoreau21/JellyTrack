package settings

import (
	"context"
	"path/filepath"
	"testing"

	"github.com/maelmoreau21/jellytrack/internal/config"
	"github.com/maelmoreau21/jellytrack/internal/database"
)

func TestGlobalSettingsDefaults(t *testing.T) {
	dbPath := filepath.Join(t.TempDir(), "settings_test.db")
	db, err := database.Open(context.Background(), config.Config{
		DatabaseDriver: "sqlite",
		DatabasePath:   dbPath,
	})
	if err != nil {
		t.Fatal(err)
	}
	defer db.Close()

	ctx := context.Background()

	// Initial settings
	s, err := GetGlobalSettings(ctx, db)
	if err != nil {
		t.Fatal(err)
	}
	if s.DefaultLocale != "en" {
		t.Errorf("expected default locale en, got %s", s.DefaultLocale)
	}
}
