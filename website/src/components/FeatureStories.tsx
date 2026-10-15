import styles from './FeatureStories.module.css';

const stories = [
  {
    id: 'data-catalog', number: '01', category: 'Data acquisition & discovery',
    title: 'Start with the right geography.',
    intro: 'Bring the search for useful data into the mapmaking process. We’re building a catalog where you can explore sources, inspect coverage, and ask the local assistant to help assemble the layers your project needs.',
    detail: 'Choose an area, compare candidate datasets, and review source terms and attribution before downloading. Ask the assistant to prepare working copies for your map while keeping the original sources intact. Online data requests remain separate from local AI processing.',
    benefits: ['Explore trails, boundaries, elevation, and context together.', 'Review coverage, source information, and attribution.', 'Refine the area and proposed layers before acquisition.'],
    image: 'catalog', width: 1600, height: 977,
    alt: 'Application concept: a data catalog, illustrative coverage map, candidate source rows, and a local assistant discussing a user-selected area and preservation of original datasets.',
    conversation: [
      ['You', 'Find trails and elevation for this area.'],
      ['Assistant', 'I found candidate sources. Review coverage and terms before downloading.'],
      ['You', 'Keep the original datasets and clip working copies to this extent.'],
      ['Assistant', 'I’ll retain the sources and prepare clipped copies. Online data requests need your approval.'],
    ],
    outcome: 'Your choice of sources and extent guides the plan. The assistant helps prepare the work, with source review kept visible.',
  },
  {
    id: 'geoprocessing', number: '02', category: 'AI-assisted geoprocessing',
    title: 'Turn a question into a clear workflow.',
    intro: 'Describe what you want to learn from your data. The assistant is being designed to translate that intent into inspectable geoprocessing steps, using the application’s spatial tools to do the calculations.',
    detail: 'For a trail-access study, that might mean choosing a projection in metres, buffering routes, clipping to a study boundary, and joining nearby facilities. You can correct the scope, check units and output layers, and review the revised plan before applying it.',
    benefits: ['Connect a geographic question to concrete processing steps.', 'Inspect distances, projections, inputs, and proposed outputs.', 'Keep source layers intact and write results to new layers.'],
    image: 'geoprocessing', width: 1600, height: 1001,
    alt: 'Application concept: trail buffers and facility points on an illustrative map, a four-step processing plan, and an AI conversation revised to preserve sources and respect a study boundary.',
    conversation: [
      ['You', 'Find facilities within 500 metres of these trails.'],
      ['Assistant', 'I’ll use a projected CRS in metres, create a buffer, then join the facilities.'],
      ['You', 'Limit it to the study boundary and keep my source layers.'],
      ['Assistant', 'Updated: clip the buffer to your boundary and write results to new layers.'],
    ],
    outcome: 'A reviewable plan connects your question to the tools and parameters that will answer it. Refine any step before it runs.',
  },
  {
    id: 'vector-editing', number: '03', category: 'AI-assisted vector refinement',
    title: 'Give every line your attention.',
    intro: 'Work directly on the artwork, or ask for a precise refinement. We’re bringing detailed vector editing and collaborative AI into the same workspace, so the assistant can help carry out your visual intent.',
    detail: 'Strengthen a trail’s stroke and casing, refine a selected curve, or explore a clearer visual hierarchy. Keep manual labels and the legend locked while you review the proposed change. Cartographic artwork and authoritative source geometry remain distinct, so a visual adjustment needn’t rewrite your geographic data.',
    benefits: ['Combine direct node editing with conversational refinement.', 'Scope changes to selected artwork and appearance properties.', 'Protect deliberate work with locks and undoable document edits.'],
    image: 'vector-editing', width: 1600, height: 1001,
    alt: 'Application concept: selected trail artwork with Bézier handles, stroke and casing controls, locked labels and source geography, and an assistant proposing narrowly scoped design changes.',
    conversation: [
      ['You', 'Make the main trail clearer without changing its mapped route.'],
      ['Assistant', 'I suggest a stronger rust stroke and a light casing. Source geometry will stay unchanged.'],
      ['You', 'Keep my labels and legend. Soften only the selected bend in the artwork.'],
      ['Assistant', 'I’ll adjust the selected artwork segment and trail appearance. Your locked labels and legend stay untouched.'],
    ],
    outcome: 'You decide which details change and which stay exactly as they are. The assistant’s proposal remains open to your corrections.',
  },
];

export function FeatureStories() {
  return <section className={styles.stories} aria-labelledby="workflows-title">
    <header className={styles.introduction}>
      <p className="eyebrow">From first source to final detail</p>
      <h2 id="workflows-title">Your intent.<br/>A shared process.</h2>
      <p>Three ways we’re designing Better Cartography to work alongside you. These illustrated workflows show the product direction; they are not demonstrations of a released build.</p>
      <nav className={styles.jumpLinks} aria-label="Explore planned workflows">
        <a href="#data-catalog">Find data ↓</a><a href="#geoprocessing">Prepare & analyze ↓</a><a href="#vector-editing">Refine the artwork ↓</a>
      </nav>
    </header>
    {stories.map(story => <article className={styles.story} id={story.id} key={story.id} aria-labelledby={`${story.id}-title`}>
      <div className={styles.heading}>
        <div><p className="eyebrow">{story.number} / {story.category}</p><h2 id={`${story.id}-title`}>{story.title}</h2></div>
        <div><p className={styles.intro}>{story.intro}</p><p>{story.detail}</p></div>
      </div>
      <figure className={styles.figure}>
        <a href={`/images/${story.image}-1600.webp`} aria-label={`Open full-size ${story.category.toLowerCase()} concept image`}>
          <img src={`/images/${story.image}-1600.webp`} srcSet={`/images/${story.image}-800.webp 800w, /images/${story.image}-1600.webp 1600w`} sizes="(max-width: 760px) calc(100vw - 40px), (max-width: 1280px) calc(100vw - 80px), 1200px" width={story.width} height={story.height} alt={story.alt} loading="lazy" decoding="async"/>
        </a>
        <figcaption><span>Application concept · Interface and features in development. Maps, labels, and analysis are illustrative.</span><a href={`/images/${story.image}-1600.webp`}>View full size ↗</a></figcaption>
      </figure>
      <div className={styles.followup}>
        <ul>{story.benefits.map(benefit => <li key={benefit}>{benefit}</li>)}</ul>
        <div><p className={styles.outcome}>{story.outcome}</p><details className={styles.transcript}><summary>Read the example conversation</summary><dl>{story.conversation.map(([speaker,line],i) => <div key={i}><dt>{speaker}</dt><dd>{line}</dd></div>)}</dl></details></div>
      </div>
    </article>)}
  </section>;
}
