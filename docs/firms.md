# FIRMS thermal detections

NASA FIRMS reports satellite detections. A point marks the centre of a hot pixel. Heat may come from industrial activity, agriculture or another source. Cloud, smoke and the time between satellite passes can hide fires. **Never use these points or their absence to assess safety, plan evacuations or choose a safe route.** Follow local emergency authorities.

## Add an observation window

1. Open Catalog and search for **FIRMS**. Choose NOAA-20 VIIRS for today or for today and the previous two dates. NASA uses UTC calendar days. Each window is a distinct product. Pick a rectangular area up to 2° wide and 2° high. Use typed bounds for an exact location.
2. Review the window, bounds, destination, transaction policy and terms. The data source is the [NASA FIRMS Area API](https://firms.modaps.eosdis.nasa.gov/api/area/), product `VIIRS_NOAA20_NRT`. The provider selects its latest range at retrieval. Planning is offline.
3. Obtain a free NASA MAP_KEY and use **Connect** to save it in Keychain for `firms.modaps.eosdis.nasa.gov`. The key is in the request's HTTPS path. Keep it out of chat, screenshot captions and copied URLs. The local Keychain test sends nothing.
4. **Add to Map** authorizes one HTTPS request with the key, area and day count. The app will not follow a redirect, retry automatically or poll for updates. The pilot accepts up to 2 MiB and 5,000 observations. If the provider sends more, choose a smaller area. This is a working snapshot with no range resume.
5. Inspect **Sources** and **Layer → Source**, including after reopening offline. Dates are UTC. The attribute table retains the observation time, instrument, confidence and processing version for each point. The source retains original point locations and the CSV digest even after edits. To update, review a new Add. The old snapshot stays intact.

## Interpret the result

- **No detections** means a valid table with no matching rows. No layer is created. **Coverage unavailable** means there was no usable response or the data could not be verified. Neither finding implies that there was an overpass with clear skies.
- **Expired** means three hours have elapsed since retrieval, including the cutoff instant. This is a local review policy. An observation can be much older than the retrieval. Check both dates. A clock earlier than retrieval is uncertain. The snapshot remains viewable offline. Printing, embedding and redistribution require another reviewed Add when stale or the clock is uncertain. Normal edition and attribution checks also apply.
- **Throttled** means wait until the stated retry time. NASA counts up to 5,000 transactions per ten minutes and one request may cost several. The local pilot reserves one whole ten-minute interval per request across its running process. A longer server Retry-After wins. Local reservations do not coordinate multiple processes, other clients or restarts. Provider limits still apply.

Use `carto --offline catalog firms firms.viirs-noaa20-1d` to inspect a window. Add `--package Map.bcarto --layer LAYER_ID` with that layer's exact product to check its dates. With the Assistant, “Show recent fires here” requests an offline proposal. The user controls account selection and Add.

## Credit and retention

Follow [NASA’s FIRMS citation guidance](https://www.earthdata.nasa.gov/data/tools/firms/citation). Credit NASA FIRMS, LANCE / EOSDIS and the VIIRS NOAA-20 near-real-time product, and state the retrieval and observation dates. Near-real-time processing can change. For scientific analysis consult the [VJ114IMG.002 standard archive](https://doi.org/10.5067/VIIRS/VJ114IMG.002) separately. The archive is not a substitute identifier for a near-real-time acquisition.
