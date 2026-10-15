import type { ReactNode } from 'react';
export function MapFigure({src,alt,caption,credit,width,height}:{src:string;alt:string;caption:string;credit:string;width:number;height:number}) { return <figure><img src={src} alt={alt} width={width} height={height} loading="lazy"/><figcaption>{caption} <span>{credit}</span></figcaption></figure> }
export function ProductStatus({children}:{children:ReactNode}) { return <aside className="note"><strong>Development note</strong><p>{children}</p></aside> }
