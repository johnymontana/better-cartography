import type { MetadataRoute } from 'next'; import {posts} from '@/generated/posts'; import {siteUrl,indexable} from '@/lib/site';
export default function sitemap():MetadataRoute.Sitemap{return indexable?[...['','/blog','/download'].map(path=>({url:siteUrl+path})),...posts.filter(p=>p.published).map(p=>({url:`${siteUrl}/blog/${p.slug}`,lastModified:p.date}))]:[]}
