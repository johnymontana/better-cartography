---
id: press-color-review
version: "1"
tools: ["host.selection.get","page.tree.list","art.tree.list","color.profile.get","color.swatch.list","color.profile.preview","art.image.get","export.preset.list","export.preset.check","page.preflight.run"]
---
# Compare press colors before print

Use after map-color and color-accessibility when the printer supplies a
CMYK profile. Keep assignment and conversion in the native color controls.
This review does not open files, rewrite values or accept print warnings.

1. Match host_selection_get, page_tree_list and art_tree_list to a single
   print page at one revision. Inspect color_profile_get. Require a valid
   working CMYK profile and let the designer select the printer's packaged
   ICC reference. Stop for missing, invalid or wrong-space profiles.
2. Review color_swatch_list. Run color_profile_preview for assign and
   convert with the same target and rendering intent. Assignment changes
   interpretation, retaining numbers. Conversion aims to preserve appearance
   and can change the numbers. Compare actual returned values by location,
   including spot alternates. Separate paints using their own profiles.
   The working profile applies across the document, beyond this page.
3. Inspect placed image resources with art_image_get. The paint preview
   cannot predict image appearance or prove that map classes remain distinct.
   For a matching named PDF/X-4 preset from export_preset_list use
   export_preset_check. Check page order, intent and unresolved resources.
4. Use page_preflight_run with the proposed output intent on the selected
   page as it stands. Rerun after any change. Ask the designer to compare
   a critical adjacent legend pair on the physical proof at delivery size
   and check separations. Follow with page-preflight, then page-export
   and delivery-review. Independent PDF/X validation is still required.
