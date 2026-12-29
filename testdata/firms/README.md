# NOAA-20 near-real-time sample

`noaa20.csv` contains the original header and all 15 rows in longitude 22.50–22.60 and latitude −28.60–−28.50 from the [public NASA FIRMS NOAA-20 global 24-hour CSV](https://firms.modaps.eosdis.nasa.gov/data/active_fire/viirs-noaa20-nrt/csv/J1_VIIRS_C2_Global_24h.csv), downloaded 2026-12-29. Credit NASA FIRMS, LANCE / EOSDIS, VIIRS NOAA-20 NRT. The original public file had 5,677,754 bytes and SHA-256 `48887bfc0a9f5f77ca74de53734a24c78358a63db5300ee63e136528d55116a7`. That URL rolls forward. Preserve this excerpt for reproducibility.

The offline test uses the three-day product and a simulated retrieval at 2026-12-29T00:00:00Z. These are real regional rows filtered from the global feed. The recording does not demonstrate an authenticated Area API call. The public file has a satellite column and no instrument column. The Area API may also supply an explicit instrument and one-letter confidence values. Never use the fixture to infer current conditions.

The Mac smoke test builds a disposable local map from `delivery.json`. The catalog parser test checks this delivery against `noaa20.csv`, including the source hash and simulated retrieval time. The Mac test exercises cold reopen and the saved feed inspector without submitting an Add request or reading a credential.
