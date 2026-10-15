export function validate(meta) {
  for (const key of ['title','description','slug','author','date','category'])
    if (typeof meta[key] !== 'string' || !meta[key].trim()) throw new Error(`Missing ${key}`);
  if (!/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(meta.slug)) throw new Error('Invalid slug');
  if (!['draft','published'].includes(meta.status)) throw new Error('Invalid status');
  if (!/^\d{4}-\d{2}-\d{2}$/.test(meta.date) || new Date(meta.date).toISOString().slice(0,10) !== meta.date) throw new Error('Invalid date');
  return meta;
}
export function isPublished(meta, now = new Date()) { return meta.status === 'published' && new Date(meta.date) <= now; }
export function allowDrafts(env) { return env.PREVIEW_DRAFTS === 'true' && (env.VERCEL_ENV === 'preview' || (!env.VERCEL_ENV && env.NODE_ENV === 'development')); }
export function xml(value) { return value.replace(/[<>&"']/g, c => ({'<':'&lt;','>':'&gt;','&':'&amp;','"':'&quot;',"'":'&apos;'}[c])); }
