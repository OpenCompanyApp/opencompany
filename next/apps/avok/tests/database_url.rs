//! Protect the boundary before a connection URL reaches the framework or sqlx.

use app::config::database::validate_url;

#[test]
fn accepts_explicit_postgres_credentials_and_database() {
    assert!(validate_url("postgres://user:pass@localhost/app?sslmode=require", false).is_ok());
    assert!(validate_url("postgresql://user@localhost/app_test", true).is_ok());
}

#[test]
fn rejects_aliases_malformed_urls_and_unsafe_test_names_without_echoing_values() {
    for url in [
        "postgres://localhost/app",
        "postgres://user@localhost/",
        "postgres://user@localhost/%61pp%2Fother",
        "postgres://user@localhost/app?user=hidden",
        "postgres://user@localhost/app?dbname=hidden",
        "postgres://user@localhost/app?options=hidden",
        "postgres://user@localhost/app?hidden=hidden",
        "postgres://user@localhost/app?sslmode=hidden",
        "postgres://user@localhost/app?sslmode=allow&sslmode=require",
        "postgres://user@localhost/app#hidden",
        "sqlite:///hidden",
    ] {
        let error = validate_url(url, false).unwrap_err();
        assert!(!error.to_string().contains("hidden"));
    }
    assert!(validate_url("postgres://user@localhost/app", true).is_err());
    assert!(
        validate_url(
            "postgres://user@localhost/app_test?application_name=avok",
            true
        )
        .is_ok()
    );
}
