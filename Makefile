DATABASE_URL ?= postgres://postgres:postgres@localhost:5432/crabbase
# Audit logs may live in their own database/schema (see [logging.database] in
# crabbase.toml). Override with logs_db=... / logs_schema=... if needed.
LOGS_DATABASE_URL ?= postgres://postgres:postgres@localhost:5432/cb_logs
LOGS_SCHEMA ?= logs

.PHONY: validate run release release-tag build test test-unit test-db test-integration test-e2e test-matrix test-raw test-raw-unit test-raw-integration cargo-test watch serve admin db-drop db-reset drop-tables logs-clear logs-truncate

validate:
	cargo check
	cargo build

# Run the default subcommand (serve)
run:
	cargo run -- serve --config crabbase.toml

# Start the API server
serve:
	cargo run -- serve --config crabbase.toml

# Start the admin dashboard
admin:
	RUST_BACKTRACE=1 RUSTFLAGS=-Awarnings RUST_LOG=info cargo run -- admin --config crabbase.toml

release:
	cd crates/admin-ui && CRABBASE_API_URL="/api" trunk build --release
	cargo build --release

# Bump/set the version, update Cargo.lock + CHANGELOG.md, commit, tag, and push
# main + tag to trigger the Release workflow (defaults to a patch bump).
# Usage:
#   make release-tag                 # bump patch
#   make release-tag version=minor   # or major
#   make release-tag version=1.2.3   # complete version
release-tag:
	./scripts/release.sh $(if $(version),$(version))

build:
	cargo build

# ==============================================================================
# 🦀 FORMATTED TEST RUNNER & FEATURE MATRIX (Human-Readable Output)
# ==============================================================================

# Run unit tests (instant, in-memory, no database required)
test-unit:
	@./scripts/run_tests.sh unit

# Run database repository tests (Postgres schema-isolated)
test-db:
	@DATABASE_URL="$(DATABASE_URL)" ./scripts/run_tests.sh db

# Run HTTP API integration tests (requires PostgreSQL)
# Usage:
#   make test-integration
#   make test-integration suite=records
#   make test-integration suite=rules
#   make test-integration suite=auth
#   make test-integration suite=validation
#   make test-integration suite=types
test-integration:
	@if [ -n "$(suite)" ]; then \
		DATABASE_URL="$(DATABASE_URL)" ./scripts/run_tests.sh $(suite); \
	else \
		DATABASE_URL="$(DATABASE_URL)" ./scripts/run_tests.sh api; \
	fi

# Run the full end-to-end stack test against a real `crabbase serve` process
# (spawns the binary, Postgres, realtime SSE, jobs, backups, logs)
test-e2e:
	@DATABASE_URL="$(DATABASE_URL)" ./scripts/run_tests.sh e2e

# Run Crabbase Feature Matrix report
# Usage:
#   make test-matrix           # runs all tests and prints live Feature Matrix
#   make test-matrix no-run=1  # prints Feature Matrix without running tests
test-matrix:
	@if [ "$(NO_RUN)" = "1" ] || [ "$(no-run)" = "1" ]; then \
		./scripts/run_tests.sh matrix --no-run; \
	else \
		DATABASE_URL="$(DATABASE_URL)" ./scripts/run_tests.sh matrix; \
	fi

# General formatted test runner
# Usage:
#   make test
#   make test suite=records
#   make test suite=rules
test:
	@if [ -n "$(crate)" ] || [ -n "$(suite)" ]; then \
		TARGET="$(crate)$(suite)"; \
		DATABASE_URL="$(DATABASE_URL)" ./scripts/run_tests.sh $$TARGET; \
	else \
		DATABASE_URL="$(DATABASE_URL)" ./scripts/run_tests.sh all; \
	fi

# ==============================================================================
# 🔍 RAW CARGO TEST RUNNERS (Full Rust assertion failures, left/right diffs & backtraces)
# ==============================================================================

# Run raw unit tests directly via cargo test
# Usage:
#   make test-raw-unit
#   make test-raw-unit test=test_compile_logical_expressions
test-raw-unit:
	RUST_BACKTRACE=1 cargo test -p crabbase_core $(if $(test),-- $(test),-- --nocapture)

# Run raw HTTP API integration tests directly via cargo test
# Usage:
#   make test-raw-integration
#   make test-raw-integration suite=access_rules_test
#   make test-raw-integration suite=records_api_test test=test_update_record_returns_full_record_json
#   make test-raw-integration test=test_list_rule_null_requires_admin
test-raw-integration:
	@if [ -n "$(suite)" ]; then \
		RUST_BACKTRACE=1 TEST_DATABASE_URL="$(TEST_DATABASE_URL)" cargo test -p crabbase_api --test $(suite) $(if $(test),-- $(test),-- --nocapture); \
	elif [ -n "$(test)" ]; then \
		RUST_BACKTRACE=1 TEST_DATABASE_URL="$(TEST_DATABASE_URL)" cargo test -p crabbase_api --tests --no-fail-fast -- $(test) --nocapture; \
	else \
		RUST_BACKTRACE=1 TEST_DATABASE_URL="$(TEST_DATABASE_URL)" cargo test -p crabbase_api --tests --no-fail-fast -- --nocapture; \
	fi

# Run raw workspace tests with full Rust panic messages & backtraces
# Usage:
#   make test-raw
#   make test-raw test=test_name
#   make test-raw crate=crabbase_core
#   make test-raw crate=crabbase_db
#   make test-raw crate=crabbase_auth
#   make test-raw suite=access_rules_test
test-raw:
	@if [ -n "$(crate)" ]; then \
		RUST_BACKTRACE=1 DATABASE_URL="$(DATABASE_URL)" cargo test -p $(crate) $(if $(test),-- $(test),-- --nocapture); \
	elif [ -n "$(suite)" ]; then \
		RUST_BACKTRACE=1 DATABASE_URL="$(DATABASE_URL)" cargo test -p crabbase_api --test $(suite) $(if $(test),-- $(test),-- --nocapture); \
	elif [ -n "$(test)" ]; then \
		RUST_BACKTRACE=1 DATABASE_URL="$(DATABASE_URL)" cargo test --workspace --no-fail-fast -- $(test) --nocapture; \
	else \
		RUST_BACKTRACE=1 DATABASE_URL="$(DATABASE_URL)" cargo test --workspace --no-fail-fast -- --nocapture; \
	fi

# Alias for test-raw
cargo-test: test-raw

watch:
	RUST_BACKTRACE=1 RUSTFLAGS=-Awarnings RUST_LOG=info bacon run -- serve --config crabbase.toml

watch-admin:
	RUST_BACKTRACE=1 RUSTFLAGS=-Awarnings RUST_LOG=info bacon run -- admin --config crabbase.toml

watch-fe:
	@cd crates/admin-ui && trunk serve

# ==============================================================================
# 🗄️ DATABASE MANAGEMENT
# ==============================================================================

# Drop all tables and reset database schemas
# Usage:
#   make db-drop
#   make db-drop force=1
#   make db-drop dry-run=1
#   make db-drop db=postgres://user:pass@host:5432/dbname
db-drop:
	@./scripts/drop_tables.sh \
		$(if $(db),--db-url $(db)) \
		$(if $(config),--config $(config)) \
		$(if $(schema),--schema $(schema)) \
		$(if $(filter 1 true,$(force)),--force) \
		$(if $(filter 1 true,$(dry-run)),--dry-run)

# Aliases for db-drop
db-reset: db-drop
drop-tables: db-drop

# Delete every row from the audit log table, keeping the table and its indexes.
# Usage:
#   make logs-clear
#   make logs-clear logs_db=postgres://user:pass@host:5432/cb_logs
#   make logs-clear logs_schema=logs
logs-clear:
	@psql "$(if $(logs_db),$(logs_db),$(LOGS_DATABASE_URL))" \
		-v ON_ERROR_STOP=1 \
		-c "SELECT count(*) AS rows_before FROM \"$(if $(logs_schema),$(logs_schema),$(LOGS_SCHEMA))\"._logs;" \
		-c "TRUNCATE TABLE \"$(if $(logs_schema),$(logs_schema),$(LOGS_SCHEMA))\"._logs;" \
		-c "SELECT count(*) AS rows_after FROM \"$(if $(logs_schema),$(logs_schema),$(LOGS_SCHEMA))\"._logs;"

# Alias for logs-clear
logs-truncate: logs-clear
