import { useState } from 'react';
import { t } from '../i18n/index.ts';
import { groupLink, sendLink, type LinkTarget } from '../lib/shareLink.ts';
import { CheckIcon, LinkIcon } from './icons.tsx';
import styles from './LinkButton.module.css';

/**
 * «Ссылка» on a deck or a test of a group (ADR 0108): one tap sends it from a phone or copies it.
 * Where the browser allows neither, the link itself appears, to be copied by hand.
 */
export function LinkButton(props: {
  code: string;
  target: LinkTarget;
  /** The deck's name, for the phone's sharing window. */
  title: string;
  /** What it links to, said in full to a screen reader; also shown if `full`. */
  label: string;
  full?: boolean;
}) {
  const { code, target, title, label, full = false } = props;
  const [state, setState] = useState<'ready' | 'copied' | 'failed'>('ready');
  const url = groupLink(code, target);
  const send = async () => {
    const result = await sendLink(title, url);
    setState(result === 'shared' ? 'ready' : result);
    if (result === 'copied') window.setTimeout(() => setState((now) => (now === 'copied' ? 'ready' : now)), 2000);
  };
  if (state === 'failed') {
    return (
      <input
        className={styles.field}
        readOnly
        value={url}
        aria-label={t.copyThisLink}
        autoFocus
        onFocus={(event) => event.target.select()}
      />
    );
  }
  return (
    <button
      type="button"
      className={styles.button}
      aria-label={state === 'copied' ? undefined : label}
      onClick={() => void send()}
    >
      {state === 'copied' ? <CheckIcon aria-hidden="true" /> : <LinkIcon aria-hidden="true" />}
      {state === 'copied' ? t.copied : full ? label : t.link}
    </button>
  );
}
