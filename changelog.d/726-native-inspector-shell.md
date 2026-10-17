Move Style, Data, History and the existing Assistant conversation into a trailing
inspector, leaving Layers in the sidebar. Compact windows expose one temporary
panel overlay, retain unfinished edits in their owning panel, and restore bounded
layout preferences independently for each open window. Tab and panel transitions
preserve raw text and typing Undo; Save validates all raw fields before accepting
their existing document commands.
Retained editor callbacks from an earlier document incarnation cannot register
drafts or issue commands after Revert, including deferred vector and raster styles
and raster metadata preparation. Native divider collapse consults the current
draft owner before hiding its panel.
Moving an active editor from a compact overlay into its dock retains keyboard
focus, selection and local typing Undo, so typing continues after the first key.
Accepted raster fields remain document-owned through debounce and metadata
checking. Save and Close refuse with a retry message while that work is pending,
and keep its inspector open until it actually settles or is explicitly retired.
