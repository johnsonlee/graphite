// Execute the same third-party TypeScript fixture that check:types validates.
import fs from 'node:fs';
import ts from 'typescript';
const source = fs.readFileSync(new URL('./types/open-dataset.ts', import.meta.url), 'utf8');
const {outputText} = ts.transpileModule(source, { compilerOptions: {target:ts.ScriptTarget.ES2022, module:ts.ModuleKind.ES2022} });
export const {graph, expected} = await import('data:text/javascript;base64,' + Buffer.from(outputText).toString('base64'));
