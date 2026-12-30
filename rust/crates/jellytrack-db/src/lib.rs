//! Database connection pools (`SQLite` and `PostgreSQL`), embedded SQL
//! migrations, driver-aware query binding, snapshot import, and test database
//! helpers.

pub mod audit;
pub mod bind;
pub mod error;
pub mod import_postgres;
pub mod lists;
pub mod media;
pub mod migrations;
pub mod open;
pub mod pool;
mod postgres_tls;
pub mod server_connection;
pub mod testdb;
pub mod time;

pub use audit::log_audit;
pub use bind::bind_query;
pub use error::{DbError, DbResult};
pub use import_postgres::{IMPORT_TABLES, ImportCount, SqliteCellValue, import_postgres};
pub use lists::{ListParam, contains_fold, contains_pattern, list_json, list_text, list_value};
pub use media::{excluded_libraries_clause, library_name_sql, parent_match_sql};
pub use migrations::{embedded_migration_versions, migrate, split_sql_statements};
pub use pool::Database;
pub use server_connection::record_server_connection;
pub use testdb::TestDatabase;
pub use time::{Timestamp, api_time, format_utc, parse_time};
