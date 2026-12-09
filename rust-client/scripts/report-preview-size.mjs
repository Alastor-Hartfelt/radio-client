import { appendFile } from 'node:fs/promises';
import { formatPreviewSizes, previewSizes } from './preview-size.mjs';

const report = formatPreviewSizes(await previewSizes(new URL('../site/', import.meta.url)));
console.log(report);
const summary = process.env.GITHUB_STEP_SUMMARY;
if (summary) await appendFile(summary, report + '\n\n');
