# Visitor map delivery check

The hosted smoke runs a scripted provider with a real document, approvals and renderer.
It does not qualify a local model or establish that the map is ready for visitors.

1. On a supported Mac, record the app commit, macOS version, model reference and pinned revision. Use full document capabilities. Open the four-layer Tetons sample. Record the saved town override and original layer IDs. Wait for final relief.
2. Open Assistant and ask “Make this a one-page visitor map with soft relief and easy-to-read towns and rivers. Keep my pinned labels and give me a PDF.” Start visitor PDF review. Record the conversation, step run IDs, observed playbook versions and digests, tool outcomes, elapsed times and warnings. Keep private paths and any personal information out of shared captures.
3. Discard the comparison and verify the map did not change. Start again, compare relief, apply one treatment, and review the label hierarchy. Verify the saved pin. A proposal alone must leave delivery on hold.
4. Confirm A4 portrait, one map frame, a short title, a key and a kilometre scale. Check the elevation credit against the linked tile, GNIS and NHD lines against SampleNotices.txt. Review the first page proof.
5. Edit only the title in Layout. In Assistant recheck the revised title. Confirm the original layer IDs, terrain recipe and frames survived and no data acquisition or terrain processing ran. Change a frame or credit as a negative control in a duplicate. It must require a fresh brief.
6. Select a PDF destination and deny permission over an existing test file. Compare the original bytes. Replay with a new destination and approve only that file. Match the job ID and published path to History. Compare the independently opened PDF with the proof. Save and reopen the editable document and verify that no write repeats.
7. On a duplicate use a frame CRS that omits relief. Verify the omission is reported, correct the frame manually, and check a new proof. Never count an incomplete file as delivery.
8. Have an independent cartographer inspect the file at 210 × 297 mm. Record file size, SHA-256, media box, count of pages, final relief, town and river legibility, pin positions, scale, key and complete source lines. Record objections or sign-off and link the permitted captures in #1135.

## Scripted evidence

The application-hosted test saves the first proof, revised PDF, PDFKit thumbnail and delivery inspector in the Mac smoke artifact. It exercises Discard, Apply, keeping existing label treatment and title-only reproof. It denies one request to replace the delivered PDF and stops a separate request before approval. Both must leave the bytes and export jobs unchanged.

On the temporary sample, the test then changes only the frame CRS. Proof preflight must identify the omitted terrain and affected frame. Native Undo must restore the original frame exactly, and a fresh preflight must check the terrain settings again. Reopening the saved map and delivery history must leave the original PDF untouched.

Separate native typography tests exercise changed label styles. The real model run and independent trim-size inspection remain open until evidence is attached.
