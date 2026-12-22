package database

import (
	"encoding/json"
	"strings"
)

var likeEscaper = strings.NewReplacer(`\`, `\\`, `%`, `\%`, `_`, `\_`)

// Text lists are native arrays in PostgreSQL and JSON text in SQLite.

// ListText selects a list column as JSON text on both databases.
func ListText(driver, column string) string {
	if driver == driverPostgres {
		return `COALESCE(to_json(` + column + `)::text,'[]')`
	}
	return `COALESCE(NULLIF(` + column + `,''),'[]')`
}

// ListValue is the argument storing a list in such a column.
func ListValue(driver string, values []string) any {
	if values == nil {
		values = []string{}
	}
	if driver == driverPostgres {
		return values
	}
	raw, _ := json.Marshal(values)
	return string(raw)
}

// ContainsFold matches a column or list text against a LIKE pattern without
// case, as SQLite does by default. Use ContainsPattern for the argument.
func ContainsFold(driver, expression string) string {
	if driver == driverPostgres {
		return expression + ` ILIKE ? ESCAPE '\'`
	}
	return expression + ` LIKE ? ESCAPE '\'`
}

// ContainsPattern escapes the wildcards typed by the user.
func ContainsPattern(text string) string {
	return "%" + likeEscaper.Replace(text) + "%"
}
