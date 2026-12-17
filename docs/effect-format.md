# OpenChroma effect files and share codes

This page describes how OpenChroma stores and shares lighting effects. It covers format
versions 1 and 2. The rules come from ADR-017, ADR-021 and ADR-028 in `docs/DECISIONS.md`.

An effect is a stack of 1 to 8 layers, drawn from the bottom up. Each layer has a
*source* (what it draws), a *blend* (how it combines with the layers below it), an
*opacity*, an optional *drive* (its opacity follows music or typing) and an optional list
of the device kinds it applies to. An effect never contains code, device layouts, device
keys or per-key paint, so an effect file can't run anything and can't tell anyone what
hardware you own.

## The effect file (`*.ocfx.json`)

An effect file is UTF-8 JSON of at most 64 KiB:

```json
{
  "format": "openchroma.effect",
  "version": 1,
  "id": "deep-sea-stars",
  "name": "Deep sea stars",
  "author": "Someone",
  "description": "Slow blue clouds with white twinkles.",
  "license": "CC0-1.0",
  "tags": ["stars", "blue"],
  "revision": 3,
  "defaults": { "color": [140, 240, 255], "accent": [10, 40, 120], "speed": 1.0 },
  "effect": {
    "layers": [
      {
        "source": {
          "kind": "noise",
          "stops": [
            { "at": 0.0, "color": "accent" },
            { "at": 0.5, "color": { "rgb": [0, 90, 140] } },
            { "at": 1.0, "color": "accent" }
          ],
          "scale": 3.0,
          "speed": 0.6
        }
      },
      {
        "source": {
          "kind": "sparkle",
          "color": "primary",
          "background": { "rgb": [0, 0, 0] },
          "density": 0.3,
          "rate": 0.8
        },
        "blend": "lighten"
      }
    ]
  }
}
```

| Field | Required | Rules |
|---|---|---|
| `format` | yes | Always `"openchroma.effect"`. |
| `version` | yes | Format version, an integer of 1 or more. This page describes versions 1 and 2. OpenChroma writes the lowest version that holds the effect: 2 only when a layer uses a gradient fill or more than 8 stops. |
| `id` | yes | 1 to 48 characters from `a-z`, `0-9` and `-`. Windows device names (`con`, `prn`, `aux`, `nul`, `com0`-`com9`, `lpt0`-`lpt9`) are not allowed. The id is the only thing a file name is built from: `<id>.ocfx.json`. |
| `name` | yes | 1 to 48 characters after cleaning (see below). |
| `author` | no | At most 48 characters. Empty by default. |
| `description` | no | At most 280 characters. Empty by default. |
| `license` | no | At most 48 characters. Default `"CC0-1.0"`. |
| `tags` | no | At most 8 tags of at most 24 characters each. Empty tags are dropped. |
| `revision` | no | Whole number, default 1. Saving an existing id in the library raises it by one. |
| `defaults` | no | Suggested scene colours and speed: `color` and `accent` as `[r, g, b]` (0 to 255), `speed` from 0.1 to 4. Applying an effect uses them only if the user asks for the effect's own colours. |
| `effect` | yes | `{ "layers": [ ... ] }`, see below. |

Unknown fields are refused anywhere in the file. A file is accepted whole or refused with
a reason; nothing is partly loaded.

Text cleaning: in `name`, `author`, `description`, `license` and `tags`, line breaks and
tabs become spaces, control characters and invisible direction marks are removed, runs of
spaces collapse to one, and leading and trailing spaces are trimmed. The length limits
apply after cleaning. Text is always shown as plain text.

## Layers

| Field | Default | Rules |
|---|---|---|
| `source` | required | One of the sources below, tagged by `kind`. |
| `blend` | `"normal"` | `"normal"`, `"add"`, `"multiply"`, `"screen"` or `"lighten"`. |
| `opacity` | `1.0` | 0 to 1. |
| `drive` | none | `{ "input": ..., "amount": ... }`. `input` is `"level"`, `"bass"`, `"mid"`, `"treble"`, `"beat"` (music) or `"keys"` (typing activity); `amount` is 0 to 1, where 1 means the opacity fully follows the input. |
| `kinds` | all devices | Device kinds the layer draws on, at most 16 entries: `"Keyboard"`, `"Mouse"`, `"Speaker"`, `"Motherboard"`, `"Strip"`, `"Monitor"`, `"Headset"`, `"Gpu"`, `"Memory"`, `"Generic"`. An empty or missing list means every device. |

An effect has 1 to 8 layers. Every number must be finite and inside its range.

### Colours (paint)

Wherever a source takes a colour, it is one of:

- `"primary"`: the scene's primary colour picker,
- `"accent"`: the scene's accent colour picker,
- `{ "rgb": [r, g, b] }`: a fixed colour, each part 0 to 255.

Effects that use `primary` and `accent` can be recoloured by whoever applies them.

### Colour stops

Gradient and noise sources take `stops`: 2 to 16 entries of
`{ "at": position, "color": paint }`, with `at` from 0 to 1 (version 1 allows at most 8).
Stops may be in any order; they are sorted by position before drawing.

### Gradient fills (version 2)

`breath`, `sparkle`, `ripple`, `reactive` and `audio` can take an optional `gradient`:

```json
"gradient": {
  "stops": [
    { "at": 0.0, "color": { "rgb": [255, 240, 170] } },
    { "at": 0.4, "color": { "rgb": [255, 120, 0] } },
    { "at": 1.0, "color": "accent" }
  ],
  "by": "progress"
}
```

When it is there, the layer takes its colours from the gradient instead of `color` (and
`accent` for audio), and `rainbow` is ignored. `stops` follow the rules above; `by` says
where on the gradient each light takes its colour (default `"progress"`):

| `by` | `reactive` | `ripple` | `sparkle` | `breath` | `audio` |
|---|---|---|---|---|---|
| `"progress"` | changes as the glow fades | changes as the ring spreads | changes as the star twinkles | the next stop's colour each breath | by loudness (each bar's height in bars and spectrum mode) |
| `"distance"` | from the key outward | across the ring's width | from the middle of the desk | from the middle of the desk | from the middle of the desk |
| `"random"` | a random point each press | a random point each ring | a random point each twinkle | a random point each breath | a fixed random point per light |
| `"position"` | where the light sits, left to right | where the light sits, left to right | where the light sits, left to right | where the light sits, left to right | along the bars' axis (left to right in level mode) |

Breathing changes colour at the dark point between breaths.

### Sources

Positions are fractions of the desk canvas. Times are scaled by the scene's speed.

| `kind` | Fields (default) and ranges | What it draws |
|---|---|---|
| `solid` | `color` | One colour everywhere. |
| `breath` | `color`; `period` (4) 0.5 to 30 s | The colour fades in and out once per period. |
| `wave` | `a`, `b`; `scale` (1) 0.1 to 10; `period` (6) 0.5 to 60 s | Two colours rolling across the desk. |
| `spectrum` | `scale` (1) 0.1 to 10; `period` (10) 0.5 to 120 s | The rainbow drifting across the desk. |
| `aurora` | `a`, `b` | Soft northern-lights movement between two colours. |
| `screen` | none | Each light shows the part of the screen it sits under. |
| `gradient` | `stops`; `shape` `"linear"`, `"radial"` or `"angular"`; `angle` (0) -360 to 360 degrees, used by linear; `scale` (1) 0.1 to 10; `scroll` (0) -4 to 4 gradient lengths per second; `wrap` `"repeat"`, `"mirror"` or `"clamp"` | A colour ramp across the desk, optionally moving. |
| `noise` | `stops`; `scale` (3) 0.1 to 20; `speed` (1) 0 to 4 | Drifting clouds coloured through the stops. |
| `sparkle` | `color`, `background`; `density` 0 to 1 (share of lights lit at once); `rate` 0.05 to 10 twinkles per second | Starlight: lights twinkle on and off independently. |
| `ripple` | `color`, `background`; `width` 0.005 to 0.3 (ring thickness in canvas widths); `speed` 0.05 to 3 (canvas widths per second); `life` 0.1 to 5 s; `rain` (0) 0 to 10 drops per second while nobody types; `rainbow` (false) gives every ring its own colour | Rings spreading from key presses, plus optional ambient drops. |
| `reactive` | `color`, `background`; `radius` (0.05) 0.01 to 0.5 canvas widths; `life` (0.9) 0.1 to 5 s fade time; `rainbow` (false) gives every press its own colour | Pressed keys light up where they sit and fade out. |
| `audio` | `mode` `"level"`, `"bars"` or `"spectrum"`; `axis` `"x"`, `"y"` or `"radius"`; `color`, `accent`, `background`; `sensitivity` (1) 0.1 to 4 | Follows the music playing on the PC: the whole layer pulses with the level, or each position shows the band under it (spectrum mode colours lows with `color` and highs with `accent`). |

Fields without a default are required for that source.

## Share codes

A share code is the same effect file packed into one line of text, so it can be pasted
into a chat or a forum post:

```
OC1-<unpadded base64url of: [flags][raw deflate of the minified JSON][checksum]>
```

| Part | Size | Content |
|---|---|---|
| prefix | 4 characters | `OC1-` |
| flags | 1 byte | 0 in format 1. Any other value means the code needs a newer OpenChroma. |
| body | variable | The effect file as minified JSON, compressed with raw DEFLATE (RFC 1951, no zlib or gzip header). |
| checksum | 4 bytes | FNV-1a 32-bit hash of the uncompressed JSON, little-endian. |

The bytes are written with the URL-safe base64 alphabet (`A-Z a-z 0-9 - _`, RFC 4648
section 5) without `=` padding.

Reading a code:

- Whitespace inside a code is ignored, because mail and chat apps wrap long lines.
- Codes longer than 12,000 characters are refused.
- Characters outside the alphabet, impossible lengths and wrong trailing bits are refused
  as damaged.
- Decompression stops at 64 KiB; a code that would unpack to more is refused.
- A checksum mismatch is reported as damage. The checksum only catches copy and paste
  mistakes; it is not a signature. There are no accounts, so there is nothing to sign
  with.
- The unpacked JSON then goes through exactly the same checks as a file.

An effect whose code would be longer than 12,000 characters can still be shared as a
file.

## On-top layers (settings, not effect files)

A scene in `settings.json` can carry `overlays`: up to 4 layers in the same layer format
as above. They are drawn after the chosen effect's own layers, so one effect plus its
overlays renders as a stack of up to 12 layers. Overlays are saved per profile and are not
part of an effect file. To share a combo, fold it into one effect first (the studio's
**Make it one custom effect**, at most 8 layers together). When the effect is Off, nothing
is drawn, overlays included.

## Versioning

- Readers accept `version` up to the highest version they know. This build reads versions
  1 and 2. Writers use the lowest version that holds the effect, so effects without
  gradient fills still open in OpenChroma 0.3.
- `format` and `version` are checked before anything else, so a newer file is reported as
  "This effect needs a newer OpenChroma" rather than as a damaged file.
- Adding a source kind, or changing the meaning of an existing field, raises the version.
  A reader that meets an unknown source `kind` also reports that a newer OpenChroma is
  needed.
- Unknown fields are refused, so a field that matters can never be silently ignored.
- A newer writer that only adds optional information still raises the version, so older
  readers say what to do instead of failing on an unknown field.

## The local library

Saved effects live in the `library` folder inside the OpenChroma settings folder, one
file per effect named `<id>.ocfx.json`, at most 500 effects. Files are written to a
temporary file first and then renamed over the old one, so a crash never leaves half a
file. Renaming an effect changes its `name` only; the id and file name stay. Applying an
effect copies its layers into the current scene, so profiles keep working when a library
file is deleted or changed.
