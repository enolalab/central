import DOMPurify from 'dompurify';
import { Marked } from 'marked';

let hookInstalled = false;

function ensureSafeLinkHook(): void {
  if (hookInstalled) return;
  hookInstalled = true;
  DOMPurify.addHook('afterSanitizeAttributes', (node) => {
    if (node.tagName === 'A') {
      const href = node.getAttribute('href') || '';
      const allowed = /^(?:https?:|mailto:)/i.test(href.trim());
      if (!allowed) {
        node.removeAttribute('href');
      } else {
        node.setAttribute('target', '_blank');
        node.setAttribute('rel', 'noopener noreferrer');
      }
    }
  });
}

const parser = new Marked({ breaks: true, gfm: true });

export function renderSafeMarkdown(text: string): string {
  ensureSafeLinkHook();
  const raw = parser.parse(text, { async: false });
  return DOMPurify.sanitize(String(raw), {
    USE_PROFILES: { html: true },
    FORBID_TAGS: ['script', 'style', 'iframe', 'object', 'embed', 'form'],
    FORBID_ATTR: ['onerror', 'onload', 'onclick', 'onmouseover', 'style'],
  });
}
