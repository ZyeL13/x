//! Ordered transactional migrations. SQL bytes are part of the on-disk contract.
use rusqlite::{params, Connection};

use super::sqlite::{random_hex, sql_error, StoreError};
use crate::domain::ids::content_hash;

pub const VERSION: i64 = 4;
pub const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("schema/001.sql")),
    (2, include_str!("schema/002.sql")),
    (3, include_str!("schema/003.sql")),
    (4, include_str!("schema/004.sql")),
];

pub fn verify(connection: &Connection) -> Result<i64, StoreError> {
    let version: i64 = connection.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if !(0..=VERSION).contains(&version) {
        return Err(StoreError::Schema);
    }
    if version > 0 {
        let rows: Vec<(i64, String)> = connection
            .prepare("SELECT version, checksum FROM schema_migrations ORDER BY version")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        if rows.len() != version as usize
            || rows
                .iter()
                .zip(MIGRATIONS)
                .any(|((v, hash), (expected, sql))| {
                    v != expected || *hash != content_hash(sql.as_bytes())
                })
        {
            return Err(StoreError::Schema);
        }
    }
    Ok(version)
}

pub fn apply(connection: &mut Connection, now: i64) -> Result<(), StoreError> {
    let current = verify(connection)?;
    for &(version, sql) in MIGRATIONS.iter().filter(|(v, _)| *v > current) {
        let transaction = connection.transaction()?;
        transaction.execute_batch(sql)?;
        #[cfg(test)]
        if std::env::var("SQ_ALPHA_TEST_MIGRATION_STOP").is_ok() {
            super::sqlite::test_checkpoint();
        }
        if version == 1 {
            let scaffold: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='scaffold_metadata')",
                [],
                |r| r.get(0),
            )?;
            let identity = if scaffold {
                transaction.query_row(
                    "SELECT installation_id,review_namespace FROM scaffold_metadata WHERE id=1",
                    [],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )?
            } else {
                (random_hex(16)?, random_hex(8)?)
            };
            // Stamp the version actually reached by this migration, not the
            // final VERSION: a database stopped (or backed up) mid-upgrade
            // must not claim a schema it does not have yet.
            transaction.execute("INSERT INTO service_state(id,schema_version,installation_id,review_namespace,last_healthy_tick) VALUES(1,?1,?2,?3,?4)", params![version,identity.0,identity.1,now])?;
            transaction.execute_batch("DROP TABLE IF EXISTS scaffold_metadata;")?;
        }
        // Every migration stamps its own version in its own transaction, so
        // future migrations inherit correct stamping without remembering
        // an UPDATE in their SQL (003/004 carry one; it is now redundant).
        transaction.execute(
            "UPDATE service_state SET schema_version=?1",
            params![version],
        )?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,checksum,applied_at) VALUES(?1,?2,?3)",
            params![version, content_hash(sql.as_bytes()), now],
        )?;
        transaction.pragma_update(None, "user_version", version)?;
        super::sqlite::event(
            &transaction,
            now,
            "migration",
            None,
            &serde_json::json!({"version":version}),
        )?;
        transaction.commit().map_err(sql_error)?;
    }
    Ok(())
}
