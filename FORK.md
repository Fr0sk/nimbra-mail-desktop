# Nimbra, with the unread count on the tray icon

This fork builds **Nimbra** from each upstream release, adds the tray-icon unread badge,
and publishes its own Windows installer and update feed.

- `main` is this build harness: the patch, the key injection and the workflow.
- `tray-badge` is the app change on its own, for a pull request to
  [nimbra-mail/desktop](https://github.com/nimbra-mail/desktop).

## What happens

Hourly, `.github/workflows/fork-release.yml` asks GitHub for the newest stable release of
`nimbra-mail/desktop`. If this fork has no release for that tag, it:

1. checks out the **release tag's source**;
2. applies `patches/tray-badge.patch`;
3. points `src/update.rs` at this fork's releases and at your update key;
4. builds `Nimbra-Setup-<version>.exe` with the upstream build steps;
5. signs `latest-windows.json` with your Ed25519 key and publishes both on a fork release
   with the same tag as upstream.

The app then sees a newer version in your fork's feed and shows the normal update card.
It never checks Nimbra's official feed, so an official release cannot replace your build.

## Once

### 1. Make an update key

Run this somewhere private (Git Bash is fine on Windows):

```sh
openssl genpkey -algorithm ED25519 -out fork-key.pem
openssl pkey -in fork-key.pem -pubout -outform DER | tail -c 32 | xxd -p -c 64
```

The second command prints 64 hex characters: the **public** half. Keep the file
`fork-key.pem`; never commit it.

### 2. Tell the fork

In **Settings > Secrets and variables > Actions**:

- **Variables** → `FORK_UPDATE_PUBLIC_KEY`: the 64 hex characters.
- **Secrets** → `FORK_UPDATE_KEY`: the whole contents of `fork-key.pem`, including the
  `BEGIN` and `END` lines.

Then enable Actions for the fork, if GitHub has not already (the **Actions** tab asks
once). In **Settings > Actions > General**, allow the actions the workflow uses.

### 3. Build and install

Run **Actions → Fork release → Run workflow** once. When it finishes, download
`Nimbra-Setup-<version>.exe` from the new release and install it.

That first install is the only manual one. From then on, the app checks
`releases/latest/download/latest-windows.json` in this fork and offers the usual restart
when a newer fork release appears.

## Notes

- `main` is a build harness, not a mirror of upstream. Don't use GitHub's **Sync fork**
  button on it; the workflow reads upstream's tags itself.
- Scheduled workflows in a fork are off until enabled, and GitHub disables them after 60
  days without repository activity. **Run workflow** still works.
- The public key in `src/update.rs` is safe to publish: it only verifies signatures. The
  private key signs them and stays in the secret.
- If upstream changes `src/tray_windows.rs`, `src/tray.rs` or `src/system.rs`, the patch
  may stop applying. The workflow fails instead of building something partial; regenerate
  the patch from `tray-badge` and commit it to `main`.
- The installer uses the same Inno Setup `AppId` as the official one, so installing this
  build upgrades the official install in place. Mail and settings stay where they are.
- The build is not Authenticode-signed, so Windows may warn the first time.
- The fork and its releases must stay public: the updater downloads the installer without
  signing in.

## Pull request

`tray-badge` has one commit with only the tray change. Open the pull request from that
branch after the idea is accepted; do not include the workflow, the patch files or the
updater URL/key changes.
