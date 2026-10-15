import { posts } from '@/generated/posts'; import {siteUrl} from '@/lib/site';
export const dynamic = 'force-static';
import { xml } from '../../../scripts/content-policy.mjs';
export function GET(){const items=posts.filter(p=>p.published).map(p=>`<item><title>${xml(p.title)}</title><link>${xml(siteUrl)}/blog/${p.slug}</link><guid>${xml(siteUrl)}/blog/${p.slug}</guid><description>${xml(p.description)}</description><pubDate>${new Date(p.date).toUTCString()}</pubDate></item>`).join('');return new Response(`<?xml version="1.0" encoding="UTF-8"?><rss version="2.0"><channel><title>Better Cartography journal</title><link>${xml(siteUrl)}/blog</link><description>On the making of maps.</description>${items}</channel></rss>`,{headers:{'Content-Type':'application/rss+xml; charset=utf-8'}})}
