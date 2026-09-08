# Signing + auto-update guide

Gnostor's desktop bundles can be signed and shipped through the Tauri 2 updater.

## 1. Generate updater signing keys

The Tauri updater verifies update bundles with an ed25519 signature.

```bash
cargo install --locked tauri-cli --version "^2"
cargo tauri signer generate -w ~/.gnostor/updater.key
# Saves: ~/.gnostor/updater.key      (private — keep secret)
#        ~/.gnostor/updater.key.pub  (public)
```

Copy the public key into `app-tauri/tauri.conf.json` under
`plugins.updater.pubkey` (replace `REPLACE_ME_WITH_BASE64_PUBKEY`).

The private key (and optional password) go to CI as secrets:

| Secret name                          | What it is                                    |
|--------------------------------------|-----------------------------------------------|
| `TAURI_SIGNING_PRIVATE_KEY`          | contents of `updater.key`                     |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | password protecting the private key (if set) |

## 2. macOS code signing + notarization

You need an Apple Developer ID Application certificate.

```bash
# Local one-time setup
security import dev-id.p12 -P "<cert-password>" -k login.keychain
APPLE_SIGNING_IDENTITY="Developer ID Application: Your Name (TEAMID)" \
APPLE_ID="you@example.com" \
APPLE_ID_PASSWORD="@keychain:notary-app-pw" \
APPLE_TEAM_ID="TEAMID" \
cargo tauri build
```

CI secrets:

| Secret                         | Purpose                              |
|-------------------------------|--------------------------------------|
| `APPLE_CERTIFICATE`            | base64-encoded `.p12`                |
| `APPLE_CERTIFICATE_PASSWORD`   | password for the .p12                |
| `APPLE_ID`                     | Apple account for notarization       |
| `APPLE_ID_PASSWORD`            | app-specific password (or @keychain) |
| `APPLE_TEAM_ID`                | 10-character team id                 |
| `APPLE_SIGNING_IDENTITY`       | matches the cert's CN                |

## 3. Windows Authenticode

Two paths:

**A. PFX certificate (CI-friendly)**
```bash
WINDOWS_CERTIFICATE=$(base64 -w0 cert.pfx) \
WINDOWS_CERTIFICATE_PASSWORD=<pfx-password> \
WINDOWS_CERT_THUMBPRINT=<sha1-thumbprint> \
cargo tauri build
```

**B. SafeNet/hardware token** — use signtool directly post-build.

## 4. Releasing

Tag a release:

```bash
git tag -a v0.1.0 -m "v0.1.0"
git push origin v0.1.0
```

`.github/workflows/release.yml` triggers, builds signed bundles for all three
OSes, and attaches them to the GitHub Release. The updater endpoint
(`https://github.com/gnostor/gnostor/releases/latest/download/latest.json`)
serves the latest signed manifest; running apps will prompt to update.

## 5. `latest.json` shape

Tauri's updater needs a `latest.json` like this hosted at the endpoint:

```json
{
  "version": "0.2.0",
  "notes": "Bug fixes + new skills marketplace",
  "pub_date": "2026-06-01T12:00:00Z",
  "platforms": {
    "darwin-aarch64": {
      "signature": "<base64 sig>",
      "url": "https://.../Gnostor_0.2.0_aarch64.app.tar.gz"
    },
    "linux-x86_64": {
      "signature": "<base64 sig>",
      "url": "https://.../gnostor_0.2.0_amd64.AppImage.tar.gz"
    },
    "windows-x86_64": {
      "signature": "<base64 sig>",
      "url": "https://.../Gnostor_0.2.0_x64-setup.nsis.zip"
    }
  }
}
```

Tauri Action (`tauri-apps/tauri-action`) generates this automatically when
`includeUpdaterJson: true`. Add it to the release workflow when ready.

## Nota (2026-07-23): sin firma por defecto

`tauri.conf.json` ya NO fija `signingIdentity` ni `certificateThumbprint`:
con esos campos apuntando a env vars inexistentes, `codesign`/`signtool`
fallaban en CI sin certificados. Ahora los bundles salen **sin firmar** por
defecto (el job `tauri bundle` pasa en las 3 plataformas). Para firmar:
macOS lee `APPLE_SIGNING_IDENTITY`/`APPLE_CERTIFICATE` del entorno
automáticamente; en Windows, pasa el thumbprint vía
`cargo tauri build --config '{"bundle":{"windows":{"certificateThumbprint":"..."}}}'`
cuando existan los secrets.

## Nota (2026-09-08): un secret vacío no es un secret ausente

`v0.2.0` salió sin `.dmg` ni `.app`. El diagnóstico fácil —"faltan los certificados de
Apple"— era falso. El binario compilaba entero (8 minutos), empezaba a empaquetar el
`.app` y moría aquí:

```
Bundling Mnemos.app …
security: SecKeychainItemImport: One or more parameters passed to a function were not valid.
Error failed to bundle project: failed codesign application: failed to import keychain certificate
```

La causa: un secret que no existe llega igualmente como **variable de entorno vacía**, y
tauri solo comprueba si está definida. Con `APPLE_CERTIFICATE=""` intentaba importar un
certificado inexistente en vez de saltarse la firma. Es el mismo patrón que ya había
tumbado la release entera con `TAURI_SIGNING_PRIVATE_KEY`.

Los workflows ahora hacen `unset` de las variables de firma que llegan vacías antes de
llamar a `cargo tauri build`, así que los bundles salen **sin firmar** en las tres
plataformas —como ya salían en Linux y Windows— en lugar de no salir. Cuando existan los
certificados de verdad, basta con rellenar los secrets: el mismo paso vuelve a firmar
solo.

**Regla para este repo:** ninguna variable de firma se pasa vacía a una herramienta que
solo mira si está definida. Vaciar un secret no es lo mismo que no ponerlo.
