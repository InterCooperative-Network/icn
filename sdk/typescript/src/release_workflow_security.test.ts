import { readFileSync } from 'fs';
import path from 'path';

// js-yaml is already present in the locked SDK toolchain through the OpenAPI
// generator; keep this policy test dependency-free at the package boundary.
// eslint-disable-next-line @typescript-eslint/no-require-imports
const yaml = require('js-yaml') as { load(source: string): unknown };

type WorkflowStep = {
  name?: string;
  uses?: string;
  run?: string;
  env?: Record<string, string>;
};

type WorkflowJob = {
  if?: string;
  needs?: string | string[];
  environment?: string | { name?: string };
  permissions?: Record<string, string>;
  steps?: WorkflowStep[];
};

type Workflow = { jobs: Record<string, WorkflowJob> };

const workflowPath = path.resolve(__dirname, '../../../.github/workflows/npm-publish.yml');
const workflow = yaml.load(readFileSync(workflowPath, 'utf8')) as Workflow;

function runs(job: WorkflowJob): string {
  return (job.steps ?? []).map(step => step.run ?? '').join('\n');
}

function uses(job: WorkflowJob): string[] {
  return (job.steps ?? []).map(step => step.uses ?? '').filter(Boolean);
}

describe('npm publication workflow security boundaries', () => {
  test('manual version input crosses into execution only through an environment variable', () => {
    const allRuns = Object.values(workflow.jobs).map(runs).join('\n');
    const versionStep = Object.values(workflow.jobs)
      .flatMap(job => job.steps ?? [])
      .find(step => step.name === 'Update version (manual dispatch)');

    expect(allRuns).not.toContain('${{ inputs.version }}');
    expect(versionStep?.env?.VERSION).toBe('${{ inputs.version }}');
    expect(versionStep?.run).toContain('set-release-version.cjs');
  });

  test('release publication derives its package version only from an SDK tag', () => {
    const build = workflow.jobs.build;
    const releaseVersionStep = (build.steps ?? [])
      .find(step => step.name === 'Set version from SDK release tag');

    expect(build.if).toContain("startsWith(github.event.release.tag_name, 'sdk-v')");
    expect(releaseVersionStep?.env?.RELEASE_TAG)
      .toBe('${{ github.event.release.tag_name }}');
    expect(releaseVersionStep?.run)
      .toContain('set-release-version.cjs --release-tag "$RELEASE_TAG"');
  });

  test('publishes only the tested immutable artifact after digest verification', () => {
    const build = workflow.jobs.build;
    const publish = workflow.jobs.publish;

    expect(build).toBeDefined();
    expect(uses(build)).toContain('actions/upload-artifact@v7');
    expect(publish).toBeDefined();
    expect(publish.needs).toBe('build');
    expect(uses(publish)).toContain('actions/download-artifact@v8');
    expect(runs(publish)).toContain('sha256sum --check');
    expect(runs(publish)).toContain('npm publish');
    expect(runs(publish)).toContain('--ignore-scripts');
  });

  test('manual dispatch cannot enter the credential-bearing publication job', () => {
    const publish = workflow.jobs.publish;
    const dryRun = workflow.jobs['manual-dry-run'];

    expect(publish.if).toContain("github.event_name == 'release'");
    expect(publish.if).toContain("startsWith(github.event.release.tag_name, 'sdk-v')");
    expect(publish.environment).toBe('npm-publish');
    expect(publish.permissions?.['id-token']).toBe('write');
    expect(dryRun.if).toBe("github.event_name == 'workflow_dispatch'");
    expect(runs(dryRun)).toContain('npm publish');
    expect(runs(dryRun)).toContain('--dry-run');
    expect(
      (dryRun.steps ?? []).some(step => step.env?.NODE_AUTH_TOKEN),
    ).toBe(false);
  });
});
