const configured = process.env.SITE_URL?.replace(/\/$/, '');
export const siteUrl = configured || 'http://localhost:3000';
if (configured && !/^https:\/\/[^/]+$/.test(configured)) throw new Error('SITE_URL must be an HTTPS origin');
export const indexable = Boolean(configured) && process.env.SITE_INDEXABLE === 'true' && process.env.VERCEL_ENV !== 'preview';
export const description = 'A cartography and vector design studio for Mac. Geographic precision, creative freedom, and collaborative local AI. In development.';
