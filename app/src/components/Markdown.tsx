// The little Markdown that insights use: headings, bullets, to-dos, bold and italics. Text only:
// nothing in an answer can become a link or HTML.
import { Fragment, type ReactNode } from "react";

function inline(text: string): ReactNode {
  return text.split(/(\*\*[^*]+\*\*|\*[^*\s][^*]*\*|`[^`]+`)/g).map((part, i) => {
    if (part.startsWith("**") && part.endsWith("**") && part.length > 4) return <b key={i} className="font-[650] text-ink">{part.slice(2, -2)}</b>;
    if (part.startsWith("*") && part.endsWith("*") && part.length > 2) return <i key={i}>{part.slice(1, -1)}</i>;
    if (part.startsWith("`") && part.endsWith("`") && part.length > 2) return <code key={i} className="rounded-md bg-[rgba(30,27,24,.05)] px-1 text-[.94em]">{part.slice(1, -1)}</code>;
    return <Fragment key={i}>{part}</Fragment>;
  });
}

export function Markdown({ text }: { text: string }) {
  return (
    <div className="text-[14px] leading-[1.55] text-ink-2" style={{ userSelect: "text" }}>
      {text.split("\n").map((raw, i) => {
        const line = raw.trimEnd();
        const heading = /^#{1,4}\s+(.*)$/.exec(line);
        if (heading) return <h4 key={i} className="mb-1 mt-3.5 text-[13px] font-[660] tracking-[-0.01em] text-ink first:mt-0">{inline(heading[1].replace(/:\s*$/, ""))}</h4>;
        const item = /^(\s*)(?:[-*•]|\d+[.)])\s+(?:\[( |x|X)\]\s+)?(.*)$/.exec(line);
        if (item) {
          const todo = item[2] !== undefined;
          return (
            <div key={i} className="flex gap-2 py-[2.5px]" style={{ paddingLeft: Math.min(3, Math.floor(item[1].length / 2)) * 16 }}>
              {todo ? (
                <span className="mt-[3px] h-[14px] w-[14px] shrink-0 rounded-[5px] bg-white" style={{ boxShadow: "inset 0 0 0 1.5px var(--h-line-2)" }} />
              ) : (
                <span className="mt-[8px] h-[5px] w-[5px] shrink-0 rounded-full bg-[var(--h-peach)]" />
              )}
              <span className="min-w-0">{inline(item[3])}</span>
            </div>
          );
        }
        return line ? <p key={i} className="py-0.5">{inline(line)}</p> : null;
      })}
    </div>
  );
}
