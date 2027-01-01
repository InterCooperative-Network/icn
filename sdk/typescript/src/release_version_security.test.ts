import { spawnSync } from 'child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'fs';
import { tmpdir } from 'os';
import path from 'path';

const versionScript = path.resolve(__dirname, '../scripts/set-release-version.cjs');

function makePackageFixture(): string {
  const directory = mkdtempSync(path.join(tmpdir(), 'icn-release-version-'));
  writeFileSync(
    path.join(directory, 'package.json'),
    JSON.stringify({ name: 'release-fixture', version: '0.1.0' }, null, 2),
  );
  writeFileSync(
    path.join(directory, 'package-lock.json'),
    JSON.stringify({
      name: 'release-fixture',
      version: '0.1.0',
      lockfileVersion: 3,
      requires: true,
      packages: { '': { name: 'release-fixture', version: '0.1.0' } },
    }, null, 2),
  );
  return directory;
}

function runVersionScript(directory: string, ...args: string[]) {
  return spawnSync(process.execPath, [versionScript, ...args], {
    cwd: directory,
    encoding: 'utf8',
  });
}

function packageVersion(directory: string, filename: string): string {
  return JSON.parse(readFileSync(path.join(directory, filename), 'utf8')).version;
}

describe('manual npm release version boundary', () => {
  const fixtures: string[] = [];

  afterEach(() => {
    while (fixtures.length > 0) {
      rmSync(fixtures.pop()!, { recursive: true, force: true });
    }
  });

  test('updates package metadata for a strict semantic version', () => {
    const directory = makePackageFixture();
    fixtures.push(directory);

    const result = runVersionScript(directory, '1.2.3-rc.1');

    expect(result.status).toBe(0);
    expect(packageVersion(directory, 'package.json')).toBe('1.2.3-rc.1');
    expect(packageVersion(directory, 'package-lock.json')).toBe('1.2.3-rc.1');
  });

  test('derives package metadata only from an SDK release tag', () => {
    const directory = makePackageFixture();
    fixtures.push(directory);

    const result = runVersionScript(directory, '--release-tag', 'sdk-v2.4.1-rc.2');

    expect(result.status).toBe(0);
    expect(packageVersion(directory, 'package.json')).toBe('2.4.1-rc.2');
    expect(packageVersion(directory, 'package-lock.json')).toBe('2.4.1-rc.2');
  });

  test.each(['v2.4.1', 'common-sense-vertical-slice-0.0.3-amd64', 'sdk-v2.4']) (
    'rejects unrelated or malformed release tag %p',
    (tag) => {
      const directory = makePackageFixture();
      fixtures.push(directory);

      const result = runVersionScript(directory, '--release-tag', tag);

      expect(result.status).not.toBe(0);
      expect(result.stderr).toContain('Invalid SDK release tag');
      expect(packageVersion(directory, 'package.json')).toBe('0.1.0');
    },
  );

  test('rejects shell metacharacters without executing them or changing metadata', () => {
    const directory = makePackageFixture();
    fixtures.push(directory);
    const marker = path.join(directory, 'injected-command-ran');

    const result = runVersionScript(directory, `1.2.3; touch ${marker}`);

    expect(result.status).not.toBe(0);
    expect(result.stderr).toContain('Invalid release version');
    expect(() => readFileSync(marker)).toThrow();
    expect(packageVersion(directory, 'package.json')).toBe('0.1.0');
    expect(packageVersion(directory, 'package-lock.json')).toBe('0.1.0');
  });

  test.each(['minor', '01.2.3', '1.2', '1.2.3+build.5', '1.2.3\nnext-command']) (
    'rejects non-canonical version input %p',
    (version) => {
      const directory = makePackageFixture();
      fixtures.push(directory);

      const result = runVersionScript(directory, version);

      expect(result.status).not.toBe(0);
      expect(result.stderr).toContain('Invalid release version');
      expect(packageVersion(directory, 'package.json')).toBe('0.1.0');
    },
  );
});
