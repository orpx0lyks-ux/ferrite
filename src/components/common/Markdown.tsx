import { Check, Copy } from "lucide-react";
import { type ComponentProps, memo, useRef, useState } from "react";
import ReactMarkdown from "react-markdown";
import rehypeHighlight from "rehype-highlight";
import remarkGfm from "remark-gfm";
import { openInBrowser } from "../../stores/browser";

function Pre({ children }: ComponentProps<"pre">) {
  const ref = useRef<HTMLPreElement>(null);
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    await navigator.clipboard.writeText(ref.current?.innerText ?? "");
    setCopied(true);
    setTimeout(() => setCopied(false), 1200);
  };
  return (
    <div className="code-block">
      <button className="icon" title="Copier le code" onClick={() => void copy()}>
        {copied ? <Check size={14} /> : <Copy size={14} />}
      </button>
      <pre ref={ref}>{children}</pre>
    </div>
  );
}

const components: ComponentProps<typeof ReactMarkdown>["components"] = {
  pre: ({ children }) => <Pre>{children}</Pre>,
  a: ({ href, children }) => (
    <a
      href={href}
      onClick={(e) => {
        e.preventDefault();
        if (href) openInBrowser(href);
      }}
    >
      {children}
    </a>
  ),
  // Une image distante permettrait à un texte malveillant de faire sortir des données.
  img: ({ alt }) => <em>[image : {alt || "sans titre"}]</em>,
};

const remark = [remarkGfm];
const rehype: ComponentProps<typeof ReactMarkdown>["rehypePlugins"] = [[rehypeHighlight, { detect: true }]];

export const Markdown = memo(({ text }: { text: string }) => (
  <div className="markdown selectable">
    <ReactMarkdown remarkPlugins={remark} rehypePlugins={rehype} components={components}>{text}</ReactMarkdown>
  </div>
));
