#!/usr/bin/env node
// Signs the update manifest (dist/Pilot-Update.json) with the Ed25519 private
// key from PILOT_UPDATE_SIGNING_KEY (base64 raw 32-byte seed) and writes the
// detached base64 signature to <manifest>.sig (dist/Pilot-Update.json.sig).
//
// Usage: node scripts/sign-update-manifest.mjs [path/to/Pilot-Update.json]
// Node 24 ESM, no npm dependencies. The private key is never printed.

import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const PKCS8_ED25519_PREFIX = Buffer.from('302e020100300506032b657004220420', 'hex');

function fail(message) {
  console.error(`Chyba: ${message}`);
  process.exit(1);
}

function decodeSeed(raw) {
  if (typeof raw !== 'string' || raw.trim() === '') {
    fail('chybí proměnná prostředí PILOT_UPDATE_SIGNING_KEY (base64 Ed25519 seed).');
  }
  const compact = raw.replace(/\s+/g, '');
  if (!/^[A-Za-z0-9+/]+={0,2}$/.test(compact)) {
    fail('PILOT_UPDATE_SIGNING_KEY není platný base64 řetězec.');
  }
  const seed = Buffer.from(compact, 'base64');
  if (seed.length !== 32) {
    fail(`PILOT_UPDATE_SIGNING_KEY musí dekódovat na 32 bajtů, má ${seed.length}.`);
  }
  if (seed.toString('base64').replace(/=+$/, '') !== compact.replace(/=+$/, '')) {
    fail('PILOT_UPDATE_SIGNING_KEY není platný base64 řetězec.');
  }
  return seed;
}

function main() {
  const seed = decodeSeed(process.env.PILOT_UPDATE_SIGNING_KEY);

  let manifestPath;
  if (process.argv[2]) {
    manifestPath = path.resolve(process.cwd(), process.argv[2]);
  } else {
    const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
    manifestPath = path.join(repoRoot, 'dist', 'Pilot-Update.json');
  }

  let manifestBytes;
  try {
    manifestBytes = fs.readFileSync(manifestPath);
  } catch (err) {
    fail(`nelze přečíst manifest ${manifestPath}: ${err.message}`);
  }
  if (manifestBytes.length === 0) {
    fail(`manifest ${manifestPath} je prázdný.`);
  }

  let privateKey;
  try {
    privateKey = crypto.createPrivateKey({
      key: Buffer.concat([PKCS8_ED25519_PREFIX, seed]),
      format: 'der',
      type: 'pkcs8',
    });
  } catch {
    fail('z PILOT_UPDATE_SIGNING_KEY se nepodařilo sestavit Ed25519 soukromý klíč.');
  }
  const publicKey = crypto.createPublicKey(privateKey);
  const signature = crypto.sign(null, manifestBytes, privateKey);
  if (!crypto.verify(null, manifestBytes, publicKey, signature)) {
    fail('vytvořený podpis se nepodařilo ověřit veřejným klíčem.');
  }

  const signaturePath = `${manifestPath}.sig`;
  try {
    fs.writeFileSync(signaturePath, signature.toString('base64'), { encoding: 'ascii' });
  } catch (err) {
    fail(`nelze uložit podpis ${signaturePath}: ${err.message}`);
  }

  console.log(`Manifest: ${manifestPath}`);
  console.log(`Podpis:   ${signaturePath}`);
}

try {
  main();
} catch (err) {
  fail(err instanceof Error ? err.message : String(err));
}
