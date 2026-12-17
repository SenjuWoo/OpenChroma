# OpenChroma community library index

This page describes the community library: a static list of shared effects that
OpenChroma can browse, download and add to My library. It covers index version 1. The
rules come from ADR-022 in `docs/DECISIONS.md`; the effect files themselves are described
in `docs/effect-format.md`.

## Privacy and when OpenChroma connects

- The community library is **off by default** (Settings > Community library, "Browse
  shared effects online"). While it is off, OpenChroma makes no network request at all.
- With it on, a request is made only when you act: opening the Community tab (once per
  session, and again only if the library address changed), pressing Refresh, or pressing
  Get on an effect. There is no polling, no update check and no telemetry.
- Each request is a plain HTTPS `GET` with the user agent `OpenChroma/<version>`. No
  cookies, no credentials and no query string are sent. The host sees your IP address,
  as with any website; nothing else about you, your devices or your library is sent.
- Only the studio has network code, and it uses the Windows HTTP stack (WinHTTP): the
  certificate store and proxy settings of Windows apply. The lighting engine and the tray
  agent contain no network code.
- A folder library on your PC (see below) never uses the network.

## Where the index lives

The Settings field "Library address" takes one of:

- empty: the official library;
- an `https://` address of an index file, such as
  `https://raw.githubusercontent.com/<owner>/<repository>/main/index.json`. An address
  that ends in `/` means `index.json` in that folder;
- a full folder path on the test hardware (for example a synced or network folder). OpenChroma
  reads `index.json` in that folder. A path ending in `.json` names the index file
  directly.

`http://` addresses, other schemes, addresses with a user name or password, a `?` query
or a `#` fragment are refused.

## Transfer rules

- HTTPS only. A redirect to an `http://` address is refused, and the final address of
  every answer is checked to still be `https://`.
- Each step (name lookup, connect, send, each read) times out after 10 seconds; a whole
  download is abandoned after 30 seconds.
- Size caps are enforced while reading: 1 MiB for the index, 64 KiB per effect. A larger
  answer is refused without being kept.
- Only HTTP status 200 is accepted.

## The index file (`index.json`)

UTF-8 JSON (a byte order mark is allowed), at most 1 MiB:

```json
{
  "format": "openchroma.index",
  "version": 1,
  "name": "Sample community library",
  "updated": "2026-12-16",
  "submit_url": "https://github.com/<owner>/<repository>/issues/new",
  "items": [
    {
      "id": "aurora-veil",
      "name": "Aurora veil",
      "author": "OpenChroma",
      "description": "Northern lights in your colours with a few quiet stars on top.",
      "tags": ["calm", "stars"],
      "revision": 2,
      "format_version": 1,
      "path": "effects/aurora-veil.ocfx.json",
      "sha256": "05c043e0f49bf1b0eabdc5adfbb1d7da00587b01b928e2abe1d21a651d1966aa",
      "size": 744,
      "needs": []
    }
  ]
}
```

| Field | Required | Rules |
|---|---|---|
| `format` | yes | Always `"openchroma.index"`. |
| `version` | yes | Index version, 1 or more. A higher version than the app knows shows "This library needs a newer OpenChroma". |
| `name` | no | Library name shown on the tab, at most 60 characters. |
| `updated` | no | Free text such as a date, at most 32 characters. |
| `submit_url` | no | `https://` page where people submit effects (see Submitting). Anything else is ignored. At most 1,000 characters, no `#` fragment, no user name. |
| `items` | yes | The effects, at most 500. Entries after the 500th are not shown. |

Each item:

| Field | Required | Rules |
|---|---|---|
| `id` | yes | The effect's id: 1 to 48 characters from `a-z`, `0-9` and `-`, as in the effect file. The downloaded file must carry the same id. |
| `name` | yes | Display name, at most 48 characters after cleaning. |
| `author` | no | At most 48 characters. |
| `description` | no | At most 280 characters. |
| `tags` | no | Up to 8 tags of at most 24 characters. |
| `revision` | no | Whole number, default 1. Should equal the file's `revision`; raise both when the effect changes. |
| `format_version` | no | The effect file's `version`, default 1. Effects newer than the app are listed as "Needs a newer OpenChroma" and cannot be downloaded. |
| `path` | yes | Where the effect file is, relative to the index (see Path rules). |
| `sha256` | yes | SHA-256 of the exact file bytes, 64 hexadecimal characters. |
| `size` | yes | Exact file size in bytes, 1 to 65,536. |
| `needs` | no | What the effect uses, shown as a hint: any of `"screen"`, `"keys"` (typing) and `"audio"` (music). Other values are ignored. |

Text is cleaned the same way as in effect files (control characters and invisible
direction marks removed, line breaks become spaces, spaces collapsed) and then cut to the
limits above. It is always shown as plain text. Unknown fields are ignored: the index is
only a listing, and each effect is checked in full when it is downloaded. An entry that
breaks a rule (bad id, path, hash or size, a duplicate id) is left out and counted as
"not valid"; the rest of the list still shows.

## Path rules

`path` is resolved under the folder that holds the index (the address up to its last
`/`, or the index's folder on disk), and only there. A path is refused when it:

- is empty, longer than 200 characters or more than 8 levels deep;
- starts with `/` or `\`, or contains `\`;
- contains `:` (so no scheme such as `https:` or `file:` and no drive letter);
- has an empty segment (`a//b`, a trailing `/`), a `.` or `..` segment, or a segment
  ending in `.`;
- uses any character other than ASCII letters, digits, `.`, `_`, `-` and `/` (this also
  rules out spaces, `%`, `?` and `#`);
- names a Windows device (`con`, `prn`, `aux`, `nul`, `com0`-`com9`, `lpt0`-`lpt9`) in
  any segment.

## Getting an effect

When you press Get, OpenChroma downloads the file at `path` and accepts it only if all of
these hold, in this order:

1. the size is exactly `size`;
2. the SHA-256 (computed by Windows, BCrypt) equals `sha256`;
3. the file passes the full effect file validation of `docs/effect-format.md`;
4. its `id` equals the item's `id`.

The effect is then saved into My library as `<id>.ocfx.json`. If an effect with the same
id is already there, it is replaced only when the download has a higher `revision`;
otherwise the app says it is already in your library. Nothing from the network is run;
an effect is data that the app draws, and applying it copies it into your scene.

## Hashing a file

The hash covers the file's exact bytes, so compute it on the file as published (watch
for line-ending conversion in Git; a `.gitattributes` line such as `*.json -text` keeps
the bytes unchanged). For example, in PowerShell:

```powershell
(Get-FileHash .\effects\aurora-veil.ocfx.json -Algorithm SHA256).Hash.ToLower()
(Get-Item .\effects\aurora-veil.ocfx.json).Length
```

or with coreutils: `sha256sum effects/aurora-veil.ocfx.json` and `wc -c`.

## Hosting your own library

A library is just files; no server software is needed.

- **GitHub repository.** Create a public repository with `index.json` at the top and the
  effect files beside it (for example in `effects/`). Use the raw address of the index
  as the library address:
  `https://raw.githubusercontent.com/<owner>/<repository>/main/index.json`. Add a
  `.gitattributes` with `*.json -text` so the published bytes match the hashes.
- **Any HTTPS web host.** Upload the same files; use the address of `index.json`.
- **A folder.** Put `index.json` and the effects in a folder (a USB stick, a shared or
  synced folder) and enter the folder's full path in Settings. Nothing goes over the
  network.

A ready example with three effects is in `scripts/fixtures/community/`; the studio's
tests read it.

## Submitting an effect

OpenChroma has no accounts and does not upload anything. When the library's index has a
`submit_url`, the Community tab offers "Share one of yours": pick an effect from My
library and press "Submit to the community". The app opens your browser at

```
<submit_url>?title=<Effect: name>&body=<name, author, description, tags and the share code>
```

(`&` instead of `?` when `submit_url` already has a query, such as
`?template=effect.md`). On GitHub, `.../issues/new` understands `title` and `body` and
opens a prefilled new issue; you review and post it under your own account. If the
address would be longer than 6,000 characters, the share code is copied to the clipboard
instead and the page opens with a note asking you to paste it.

The library's maintainers then check the effect, add the file and its entry to
`index.json`, and it appears for everyone on their next Refresh.
