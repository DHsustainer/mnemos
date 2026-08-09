//! Que abrir con la clave equivocada falle **antes** de escribir nada.
//!
//! El cifrado de campo tolera texto claro a propósito: `decrypt_maybe` devuelve tal cual
//! lo que no empieza por `enc:`, y así una base existente se va cifrando poco a poco según
//! se reescribe. Esa tolerancia es correcta para migrar, y es exactamente lo que hace
//! peligroso equivocarse de clave:
//!
//! - **Con la clave equivocada**, cada campo cifrado falla al descifrar y `decrypt_maybe`
//!   devuelve el propio `enc:…` como si fuera el contenido. El agente lee basura y la
//!   toma por memoria: ni un error, ni una fila vacía. Solo un `warn!` en un log.
//! - **Sin clave sobre una base cifrada**, no falla nada: lo viejo se lee como `enc:…` y
//!   lo nuevo se escribe en claro. El resultado es una base medio cifrada que ninguna
//!   clave puede volver a leer entera.
//!
//! Los dos casos son silenciosos, irreversibles a poco que se escriba encima, y afectan a
//! lo más privado que guarda el sistema. Así que aquí se cambia el trato: **al abrir se
//! verifica la clave contra un centinela y, si no cuadra, no se abre.**
//!
//! # Cómo se verifica una base que aún no tiene centinela
//!
//! Escribir el centinela a ciegas la primera vez no serviría de nada: sellaría como buena
//! la clave que estuviera puesta en ese momento, incluida una equivocada. Así que en las
//! bases heredadas la clave se contrasta contra **contenido real ya cifrado**; solo cuando
//! ese contenido descifra bien se estampa el centinela. Si no hay nada cifrado, no hay
//! nada que proteger y la base pasa a estar sellada con la clave nueva.

use crate::cipher::Cipher;
use crate::error::{Error, Result};
use sqlx::SqlitePool;

/// Texto del centinela. Versionado: si algún día cambia el esquema de cifrado, el valor
/// nuevo distingue una base sellada por una versión anterior.
const SENTINEL: &str = "mnemos-key-check-v1";

/// Columnas donde buscar contenido cifrado en una base heredada, en orden de probabilidad
/// de tener filas.
const CONTENT_COLUMNS: &[(&str, &str)] = &[
    ("episodes", "content"),
    ("facts", "object"),
    ("core_memories", "content"),
    ("brain_notes", "content"),
];

/// Verifica la clave contra la base y sella la base si hace falta.
///
/// Se llama al abrir, después de las migraciones y **antes** de que nada escriba.
pub async fn verify(pool: &SqlitePool, cipher: Option<&Cipher>) -> Result<()> {
    let stored: Option<(String,)> = sqlx::query_as("SELECT sentinel FROM key_check WHERE id = 1")
        .fetch_optional(pool)
        .await?;

    match (stored, cipher) {
        // Base sellada y clave puesta: el caso normal a partir del segundo arranque.
        (Some((sealed,)), Some(cipher)) => {
            if cipher.decrypt(&sealed).ok().as_deref() == Some(SENTINEL) {
                Ok(())
            } else {
                Err(Error::WrongKey)
            }
        }
        // Base sellada y sin clave: está cifrada y no hay con qué leerla.
        (Some(_), None) => Err(Error::MissingKey),
        // Sin sellar y con clave: base nueva, o heredada de antes de esta guardia.
        (None, Some(cipher)) => {
            if let Some(sample) = encrypted_sample(pool).await? {
                // Heredada y cifrada: la clave se gana el centinela descifrando contenido
                // real, no estampándose a sí misma.
                if cipher.decrypt(&sample).is_err() {
                    return Err(Error::WrongKey);
                }
            }
            seal(pool, cipher).await
        }
        // Sin sellar y sin clave: solo es un problema si ya hay contenido cifrado.
        (None, None) => {
            if encrypted_sample(pool).await?.is_some() {
                Err(Error::MissingKey)
            } else {
                Ok(())
            }
        }
    }
}

async fn seal(pool: &SqlitePool, cipher: &Cipher) -> Result<()> {
    sqlx::query("INSERT OR REPLACE INTO key_check (id, sentinel) VALUES (1, ?1)")
        .bind(cipher.encrypt(SENTINEL))
        .execute(pool)
        .await?;
    Ok(())
}

/// Primer valor cifrado que aparezca en el contenido, si lo hay.
///
/// El `LIKE 'enc:%'` recorre la tabla hasta el primer acierto. Solo se ejecuta cuando
/// falta el centinela —es decir, una vez en la vida de la base— así que el escaneo se
/// paga una sola vez y a cambio de no poder corromper el contenido.
async fn encrypted_sample(pool: &SqlitePool) -> Result<Option<String>> {
    for (table, column) in CONTENT_COLUMNS {
        let sql = format!("SELECT {column} FROM {table} WHERE {column} LIKE 'enc:%' LIMIT 1");
        // Una tabla que aún no existe (base a medio migrar) no es un error aquí: es
        // simplemente un sitio donde no hay nada cifrado que mirar.
        if let Ok(Some((value,))) = sqlx::query_as::<_, (String,)>(&sql)
            .fetch_optional(pool)
            .await
        {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_A: &str = "aa00000000000000000000000000000000000000000000000000000000000011";
    const KEY_B: &str = "bb00000000000000000000000000000000000000000000000000000000000022";

    async fn pool() -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::raw_sql(include_str!("../migrations/005_keyguard.sql"))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE facts (object TEXT)")
            .execute(&pool)
            .await
            .unwrap();
        pool
    }

    fn cipher(hex: &str) -> Cipher {
        Cipher::from_hex(hex).unwrap()
    }

    async fn put_encrypted_fact(pool: &SqlitePool, c: &Cipher, text: &str) {
        sqlx::query("INSERT INTO facts (object) VALUES (?1)")
            .bind(c.encrypt(text))
            .execute(pool)
            .await
            .unwrap();
    }

    /// Base nueva: la primera apertura sella, la segunda reconoce.
    #[tokio::test]
    async fn seals_on_first_open_and_accepts_the_same_key() {
        let pool = pool().await;
        verify(&pool, Some(&cipher(KEY_A))).await.unwrap();
        verify(&pool, Some(&cipher(KEY_A))).await.unwrap();

        let (sealed,): (String,) = sqlx::query_as("SELECT sentinel FROM key_check WHERE id = 1")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(sealed.starts_with("enc:"), "el centinela debe ir cifrado");
        assert_ne!(sealed, SENTINEL, "y no en claro");
    }

    /// El caso que hoy devuelve basura como si fuera memoria.
    #[tokio::test]
    async fn rejects_the_wrong_key() {
        let pool = pool().await;
        verify(&pool, Some(&cipher(KEY_A))).await.unwrap();

        let err = verify(&pool, Some(&cipher(KEY_B))).await.unwrap_err();
        assert!(matches!(err, Error::WrongKey), "fue {err:?}");
        assert!(
            err.to_string().contains("MNEMOS_KEY"),
            "el error debe decir qué mirar: {err}"
        );
    }

    /// El caso que hoy produce una base medio cifrada.
    #[tokio::test]
    async fn refuses_to_open_an_encrypted_db_without_a_key() {
        let pool = pool().await;
        verify(&pool, Some(&cipher(KEY_A))).await.unwrap();

        let err = verify(&pool, None).await.unwrap_err();
        assert!(matches!(err, Error::MissingKey), "fue {err:?}");
    }

    /// Una base sin cifrar sigue abriéndose sin clave: la guardia no estorba a quien no
    /// usa cifrado, que es la configuración por defecto.
    #[tokio::test]
    async fn plaintext_db_opens_without_a_key() {
        let pool = pool().await;
        sqlx::query("INSERT INTO facts (object) VALUES ('en claro')")
            .execute(&pool)
            .await
            .unwrap();
        verify(&pool, None).await.unwrap();
    }

    /// Activar el cifrado sobre una base en claro sigue permitido — es la migración
    /// gradual que documenta `cipher.rs`.
    #[tokio::test]
    async fn enabling_encryption_on_a_plaintext_db_is_allowed() {
        let pool = pool().await;
        sqlx::query("INSERT INTO facts (object) VALUES ('en claro')")
            .execute(&pool)
            .await
            .unwrap();
        verify(&pool, Some(&cipher(KEY_A))).await.unwrap();
        verify(&pool, Some(&cipher(KEY_A))).await.unwrap();
    }

    /// Base heredada: cifrada de antes de que existiera el centinela. La clave correcta
    /// tiene que poder sellarla.
    #[tokio::test]
    async fn legacy_encrypted_db_gets_sealed_by_the_right_key() {
        let pool = pool().await;
        let c = cipher(KEY_A);
        put_encrypted_fact(&pool, &c, "un recuerdo").await;

        verify(&pool, Some(&c)).await.unwrap();
        let n: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM key_check")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            n.0, 1,
            "debe quedar sellada tras verificarse contra contenido"
        );
    }

    /// Y la incorrecta NO, aunque no haya centinela contra el que compararse: se contrasta
    /// contra contenido real. Sin esto, la primera apertura sellaría la clave equivocada.
    #[tokio::test]
    async fn legacy_encrypted_db_rejects_the_wrong_key() {
        let pool = pool().await;
        put_encrypted_fact(&pool, &cipher(KEY_A), "un recuerdo").await;

        let err = verify(&pool, Some(&cipher(KEY_B))).await.unwrap_err();
        assert!(matches!(err, Error::WrongKey), "fue {err:?}");

        let n: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM key_check")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n.0, 0, "una clave rechazada no puede dejar huella");
    }

    /// Base heredada y cifrada, abierta sin clave: hay que negarse aunque no haya
    /// centinela, porque escribir aquí es lo que produce la base medio cifrada.
    #[tokio::test]
    async fn legacy_encrypted_db_refuses_to_open_without_a_key() {
        let pool = pool().await;
        put_encrypted_fact(&pool, &cipher(KEY_A), "un recuerdo").await;

        let err = verify(&pool, None).await.unwrap_err();
        assert!(matches!(err, Error::MissingKey), "fue {err:?}");
    }
}
