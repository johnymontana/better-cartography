import type { MDXComponents } from 'mdx/types';
import { MapFigure, ProductStatus } from './components/MapFigure';
export function useMDXComponents(components: MDXComponents): MDXComponents { return { MapFigure, ProductStatus, ...components }; }
