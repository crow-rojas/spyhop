# Treile icon and logo

A treile, or queltehue (southern lapwing), standing on the ground and keeping watch: its thin
crest swept back and its black breast, one white bird on a black rounded square, in the same
family as Orca's icon. The eye and the breast are cut out with a mask, so the mark stays one
color.

| File | Use |
| --- | --- |
| `icon.svg` | The app icon: black rounded square, white mark. |
| `icon-mono.svg` | The mark alone in `currentColor`, for status bars and monochrome places. |
| `logo.svg`, `logo-dark.svg` | Icon and "Treile" wordmark, for light and dark backgrounds. The wordmark is Liberation Sans Bold (SIL OFL 1.1) turned into outlines, so it needs no font. |
| `icon-{16,32,128,512,1024}.png` | `icon.svg` rendered. |
| `icon.ico` | 16, 32, 48 and 256 px, for `treile.exe` (`crates/treile/build.rs`). |

Used by the README header, the phone page (`/favicon.svg`, `/apple-touch-icon.png`), the Orca
plugin (`plugin/assets/icon.png`, a copy of `icon-512.png`) and `treile.exe`.

Rendering, after editing an SVG (resvg and usvg 0.50.0, `cargo install resvg usvg`):

```sh
cd assets
for s in 16 32 128 512 1024; do resvg -w $s -h $s icon.svg icon-$s.png; done
cp icon-512.png ../plugin/assets/icon.png
resvg -w 180 -h 180 icon.svg ../web/apple-touch-icon.png
```

`icon.ico` packs PNG renders at 16, 32, 48 and 256 px (an ICO header plus the four PNGs, written
with a few lines of Python's `struct`). The logos come from a source SVG with a
`<text>` element, converted with
`usvg --use-font-file LiberationSans-Bold.ttf --skip-system-fonts`.
