use super::{
    checkpoint::{meta, set_meta},
    schema,
};
use crate::inbox::sql::Db;
use anyhow::{Result, bail};

// Append migrations in version order. V1 also repairs missing tables and indexes on reopen.
const MIGRATIONS: &[(i64, &[&str])] = &[
    (1, schema::V1),
    (2, schema::V2),
    (3, schema::V3),
    (4, schema::V4),
    (5, schema::V5),
    (6, schema::V6),
    (7, schema::V7),
    (8, schema::V8),
    (9, schema::V9),
    (10, schema::V10),
    (11, schema::V11),
    (12, schema::V12),
    (13, schema::V13),
    (14, schema::V14),
    (15, schema::V15),
    (16, schema::V16),
    (17, schema::V17),
    (18, schema::V18),
    (19, schema::V19),
    (20, schema::V20),
    (21, schema::V21),
    (22, schema::V22),
    (23, schema::V23),
];

pub(super) fn apply(db: &mut dyn Db) -> Result<()> {
    db.query(schema::META, &[])?;
    let version = meta(db, "schema_version")?;
    let supported = MIGRATIONS.last().map_or(0, |&(number, _)| number);
    if version > supported {
        bail!(
            "the inbox database has schema {version}, newer than this build supports ({supported})"
        );
    }
    for &(number, statements) in MIGRATIONS {
        if number == 1 || number > version {
            for statement in statements {
                db.query(statement, &[])?;
            }
        }
    }
    if version < supported {
        set_meta(db, "schema_version", supported)?;
    }
    // Activity and its delivery outbox (idempotent; C3).
    crate::inbox::activity::migrate(db)?;
    Ok(())
}
