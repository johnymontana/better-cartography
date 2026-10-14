import type { Metadata } from 'next'; import { notFound } from 'next/navigation'; import { posts } from '@/generated/posts'; import { Signup } from '@/components/Signup';
export const dynamicParams = false;
export function generateStaticParams(){return posts.map(({slug})=>({slug}))}
type Props = {params:Promise<{slug:string}>};
async function getPost(props:Props){const {slug}=await props.params;return posts.find(p=>p.slug===slug)??notFound()}
export async function generateMetadata(props:Props):Promise<Metadata>{const p=await getPost(props);return {title:p.title,description:p.description,alternates:{canonical:`/blog/${p.slug}`},...(!p.published ? {robots:{index:false,follow:false}} : {}),openGraph:{type:'article',title:p.title,description:p.description,publishedTime:p.date,authors:[p.author]}}}
export default async function Article(props:Props){const p=await getPost(props);const {default:Content}=await p.load();return <><article className="reading"><a href="/blog">← All studio notes</a>{!p.published&&<p className="notice">Draft preview — not published</p>}<p className="eyebrow">{p.category}</p><h1>{p.title}</h1><p className="fine">{p.author} · <time dateTime={p.date}>{p.date}</time></p><Content/></article><Signup/></> }
