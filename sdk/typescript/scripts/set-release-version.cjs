#!/usr/bin/env node

const { spawnSync } = require('child_process');

const semverPattern = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9]\d*|\d*[A-Za-z-][0-9A-Za-z-]*))*))?$/;
const args = process.argv.slice(2);
let version;

if (args[0] === '--release-tag') {
  const tag = args[1];
  if (
    args.length !== 2 ||
    typeof tag !== 'string' ||
    !tag.startsWith('sdk-v') ||
    !semverPattern.test(tag.slice('sdk-v'.length))
  ) {
    console.error('Invalid SDK release tag: expected sdk-v followed by canonical SemVer');
    process.exit(2);
  }
  version = tag.slice('sdk-v'.length);
} else if (args.length === 1) {
  version = args[0];
}

if (
  typeof version !== 'string' ||
  version.length === 0 ||
  version.length > 128 ||
  /[\r\n]/.test(version) ||
  !semverPattern.test(version)
) {
  console.error('Invalid release version: expected a canonical SemVer value');
  process.exit(2);
}

const npmCommand = process.platform === 'win32' ? 'npm.cmd' : 'npm';
const result = spawnSync(
  npmCommand,
  ['version', version, '--no-git-tag-version'],
  { stdio: 'inherit', shell: false },
);

if (result.error) {
  console.error(`Failed to update package version: ${result.error.message}`);
  process.exit(1);
}

process.exit(result.status ?? 1);
