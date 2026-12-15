// Prints raw, gzip -9 and brotli (quality 11) sizes of each file given.
// Usage: node tools/sizes.mjs <file>...
import { readFileSync } from "node:fs";
import { gzipSync, brotliCompressSync, constants } from "node:zlib";

const kib = (n) => (n / 1024).toFixed(1);
for (const file of process.argv.slice(2)) {
  const bytes = readFileSync(file);
  const gzip = gzipSync(bytes, { level: 9 }).length;
  const brotli = brotliCompressSync(bytes, {
    params: { [constants.BROTLI_PARAM_QUALITY]: 11 },
  }).length;
  console.log(`${file}\traw ${kib(bytes.length)} KiB\tgzip ${kib(gzip)} KiB\tbrotli ${kib(brotli)} KiB`);
}
