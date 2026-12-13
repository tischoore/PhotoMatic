use std::sync::OnceLock;

use rusqlite_migration::{Migrations, M};

fn migrations() -> &'static Migrations<'static> {
    static MIGRATIONS: OnceLock<Migrations> = OnceLock::new();
    MIGRATIONS.get_or_init(|| {
        Migrations::new(vec![
            M::up(include_str!("migrations/0001_initial.sql")),
            M::up(include_str!("migrations/0002_add_design_library.sql")),
            M::up(include_str!("migrations/0003_add_paper_sizes.sql")),
            M::up(include_str!("migrations/0004_paper_size_order.sql")),
            // M::up(include_str!("migrations/0005_....sql")),  <- next migration goes here
        ])
    })
}

pub fn apply(conn: &mut rusqlite::Connection) -> Result<(), rusqlite_migration::Error> {
    migrations().to_latest(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_are_valid() {
        assert!(migrations().validate().is_ok());
    }
}
