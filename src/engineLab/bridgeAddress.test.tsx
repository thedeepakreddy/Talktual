// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { EnginePage } from '../pages/EnginePage';
import { bridgeAddress, remoteHost } from './bridgeAddress';

afterEach(() => {
  cleanup();
  vi.unstubAllEnvs();
  vi.resetModules();
});

describe('the bridge address', () => {
  it('turns a web address, as copied from a browser, into a socket address', () => {
    expect(bridgeAddress(' https://lab.example/ ')).toBe('wss://lab.example');
    expect(bridgeAddress('http://localhost:8091')).toBe('ws://localhost:8091');
    expect(bridgeAddress('https://lab.example/#/engine')).toBe('wss://lab.example');
    expect(bridgeAddress('ws://127.0.0.1:8091')).toBe('ws://127.0.0.1:8091');
  });

  it('knows an engine on this computer from one on the internet', () => {
    for (const local of ['ws://127.0.0.1:8091', 'ws://localhost:8091', 'ws://[::1]:8091']) expect(remoteHost(local)).toBeNull();
    expect(remoteHost('wss://lab.example')).toBe('lab.example');
    expect(remoteHost('ws://localhost.lab.example')).toBe('localhost.lab.example');
    expect(remoteHost('ws://192.168.1.5:8091')).toBe('192.168.1.5:8091');
    expect(remoteHost('not an address')).toBeNull();
  });

  it('can be the address the page came from', async () => {
    vi.stubEnv('VITE_CE_BRIDGE_URL', 'same-origin');
    vi.resetModules();
    const { CE_BRIDGE_URL } = await import('../lib/config');
    expect(CE_BRIDGE_URL).toBe(`ws://${window.location.host}`);
  });
});

describe('Engine Lab with an engine on the internet', () => {
  const page = () => {
    const opened: string[] = [];
    const sock = { readyState: 0, binaryType: '', send() {}, close() {}, onopen: null, onmessage: null, onerror: null, onclose: null };
    const openSocket = (u: string) => {
      opened.push(u);
      return sock as never;
    };
    render(<EnginePage language={{ code: 'en', bcp47: 'en-US' }} deps={{ openSocket }} />);
    return { opened, sock: sock as unknown as { onopen: () => void; onerror: () => void } };
  };

  it('says where the voice goes before anything is sent there', () => {
    const { opened } = page();
    expect(document.body.textContent).toContain('Audio goes to the bridge on this computer');
    fireEvent.change(screen.getByLabelText('Bridge address'), { target: { value: 'https://lab.example/' } });
    const said = document.body.textContent!;
    expect(said).toContain('your voice leaves this device and goes over the internet to lab.example');
    expect(said).toContain('Audio goes over the internet to the engine at lab.example');
    expect(said).not.toContain('on this computer');
    expect(opened).toEqual([]);
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
    expect(opened).toEqual(['wss://lab.example']);
  });

  it('goes on saying it while connected, whatever is typed next', () => {
    const { sock } = page();
    const box = screen.getByLabelText('Bridge address');
    fireEvent.change(box, { target: { value: 'https://lab.example/' } });
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
    act(() => sock.onopen());
    fireEvent.change(box, { target: { value: 'ws://127.0.0.1:8091' } });
    expect(document.body.textContent).toContain('goes over the internet to lab.example');
    expect(document.body.textContent).not.toContain('on this computer');
  });

  it('says that a hosted engine may be waking up', () => {
    const { sock } = page();
    fireEvent.change(screen.getByLabelText('Bridge address'), { target: { value: 'https://lab.example/' } });
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }));
    act(() => sock.onerror());
    expect(screen.getByRole('alert').textContent).toMatch(/not reachable at wss:\/\/lab.example.*wait a minute/);
  });
});
