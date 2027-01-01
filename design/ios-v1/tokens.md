# Interaction and type

Use points for layout and picking. Keep the rendered map at its own scale. The design
reference for panels and controls is [the iOS contract](../../docs/design/ios.md#accessibility).

## Reader · RD-23

| Element | SwiftUI style | Interaction |
| --- | --- | --- |
| Screen or sheet title | `.title2` or `.headline` | Wrap before hiding a dismissal control |
| List value, note and search text | `.body` | Give rows room to grow vertically |
| Edition, position and accuracy | `.subheadline` | Keep a value and its unit together |
| Credit and secondary context | `.footnote` or `.caption` | Keep credits readable against the map |
| Toolbar and map controls | System symbols with text labels for accessibility | At least 44 × 44 pt, including padding |

At the largest Dynamic Type setting (`.accessibility5`), allow panels to scroll. Use
`reader-15-access-largest` for the textual alternative. Map labels are baked pixels.
Compare `reader-15-access-nearby` for distance and bearing, and `reader-15-access-none`
for a map without pickable content.

## iPad · PD-20, PD-21, PD-25, PD-27

The glyph stays the same size across inputs. The region that accepts the input changes.
Keep adjacent hit regions separate and put the rotation handle at least 44 pt from
the label quad. Touch controls have a minimum size of 44 × 44 pt.

| Region | Pointer | Pencil | Finger |
| --- | ---: | ---: | ---: |
| Feature or label pick tolerance | 4 | 6 | 16 |
| Handle radius | 7 | 10 | 22 |
| Rotation handle radius | 9 | 12 | 22 |

Use Dynamic Type in the sidebar and inspector. Preserve the draft, insertion point
and scroll when changing tiers. Compact is below 700 pt, narrow is 700–899 pt,
medium is 900–1099 pt and wide starts at 1100 pt. A compact inspector opens as a sheet.
At narrow width one temporary panel fits over the map. At medium width the sidebar
overlays the map and the inspector docks. At wide width both dock.
