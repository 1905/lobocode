import { expect, test } from 'vitest';
import {
  changes,
  loadFields,
  cloudProviders,
  pickerValue,
  providerTargets,
  savedMessage,
  maskNew,
} from './settings';
import type { Readiness } from '../proto/Readiness';
import type { ConfigShow } from '../proto/ConfigShow';
test('SSH is the only connection; a saved public tunnel migrates on save', () => {
  const fresh = loadFields();
  expect(fresh.plain.LOBO_CONNECTION).toBe('ssh');
  expect(fresh.plain).not.toHaveProperty('LOBO_DOMAIN');
  expect(fresh.secrets).not.toHaveProperty('CF_TUNNEL_TOKEN');
  const legacy = {
    values: { LOBO_CONNECTION: 'cloudflare' },
    set: { LOBO_DOMAIN: true, CF_TUNNEL_TOKEN: true },
  } as unknown as ConfigShow;
  const fields = loadFields(legacy);
  expect(fields.plain.LOBO_CONNECTION).toBe('ssh');
  expect(changes(fields, legacy.values).LOBO_CONNECTION).toBe('ssh');
});
test('only changed values, keep or remove secrets', () => {
  const f = loadFields();
  f.plain = { LOBO_DOMAIN: 'lobo.x.cc', LOBO_MIN_MBPS: '150', LOBO_CTX: '' };
  f.secrets = {
    RUNPOD_API_KEY: '',
    VASTAI_API_KEY: '-',
    CF_TUNNEL_TOKEN: ' new-token ',
  };
  expect(
    changes(f, {
      LOBO_DOMAIN: 'lobo.x.cc',
      LOBO_MIN_MBPS: '100',
      LOBO_CTX: '',
      VASTAI_API_KEY: '3f9c…c0de',
    }),
  ).toEqual({
    LOBO_MIN_MBPS: '150',
    VASTAI_API_KEY: '',
    CF_TUNNEL_TOKEN: 'new-token',
  });
});
test('cloud saves preserve local CLI config and unchanged effective defaults', () => {
  const config = {
    values: {
      LOBO_PROVIDER: 'runpod',
      LOBO_MODEL: 'q6',
      LOBO_CONNECTION: 'ssh',
      LOBO_WEIGHTS_DIR: '/example/weights',
      LOBO_LOCAL_PORT: '8931',
    },
    set: {},
  } as unknown as ConfigShow;
  const fields = loadFields(config);
  expect(fields.plain).not.toHaveProperty('LOBO_WEIGHTS_DIR');
  expect(fields.plain).not.toHaveProperty('LOBO_LOCAL_PORT');
  expect(changes(fields, config.values)).toEqual({});
  fields.secrets.RUNPOD_API_KEY = ' new-key ';
  expect(changes(fields, config.values)).toEqual({ RUNPOD_API_KEY: 'new-key' });
});
test('pod image starts from the effective image and clears to the default', () => {
  const image = 'ghcr.io/1905/lobocode:latest-qwen4-q4';
  const config = {
    values: { LOBO_CONNECTION: 'ssh', LOBO_IMAGE: image },
    set: { LOBO_IMAGE: false },
  } as unknown as ConfigShow;
  const fields = loadFields(config);
  expect(fields.plain.LOBO_IMAGE).toBe(image);
  expect(changes(fields, config.values)).toEqual({});
  fields.plain.LOBO_IMAGE = ' ghcr.io/sandquattro/lobocode:test-q5 ';
  expect(changes(fields, config.values)).toEqual({
    LOBO_IMAGE: 'ghcr.io/sandquattro/lobocode:test-q5',
  });
  fields.plain.LOBO_IMAGE = '';
  expect(changes(fields, config.values)).toEqual({ LOBO_IMAGE: '' });
});
test('provider targets and saved text', () => {
  const r = {
    local_supported: true,
    providers: ['local', 'runpod', 'unknown', 'vast', 'lium'],
  } as Readiness;
  expect(providerTargets(r)).toEqual({
    options: ['runpod', 'vast', 'lium'],
    def: 'runpod',
  });
  expect(providerTargets({ ...r, providers: [] })).toBeNull();
  expect(providerTargets({ ...r, providers: ['local'] })).toBeNull();
  expect(cloudProviders(r.providers)).toEqual(['runpod', 'vast', 'lium']);
  const fields = loadFields();
  fields.plain.LOBO_PROVIDER = 'local';
  expect(pickerValue(fields, 'LOBO_PROVIDER', 'runpod')).toBe('runpod');
  expect(pickerValue(fields, 'LOBO_MODEL', 'q6')).toBe('q6');
  fields.plain.LOBO_MODEL = 'q8';
  expect(pickerValue(fields, 'LOBO_MODEL', 'q6')).toBe('q8');
  expect(savedMessage(1)).toBe('saved 1 key');
  expect(savedMessage(3)).toBe('saved 3 keys');
  expect(maskNew('sk-0123456789abcdef')).toBe('sk-0…cdef  (new, unsaved)');
});
