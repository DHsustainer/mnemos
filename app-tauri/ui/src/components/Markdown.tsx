import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { Prism as SyntaxHighlighter } from "react-syntax-highlighter";
import { oneDark } from "react-syntax-highlighter/dist/esm/styles/prism";

export default function Markdown({ children }: { children: string }) {
  return (
    <ReactMarkdown
      remarkPlugins={[remarkGfm]}
      components={{
        code({ className, children, ...props }) {
          const match = /language-(\w+)/.exec(className || "");
          const text = String(children).replace(/\n$/, "");
          const isInline = !text.includes("\n");
          if (isInline) {
            return (
              <code
                className="bg-bg/60 border border-border rounded px-1 py-[1px] text-[0.85em]"
                {...props}
              >
                {children}
              </code>
            );
          }
          return (
            <SyntaxHighlighter
              language={match ? match[1] : "text"}
              style={oneDark as any}
              customStyle={{
                margin: "0.5rem 0",
                borderRadius: "0.5rem",
                fontSize: "0.8rem",
              }}
              wrapLongLines
            >
              {text}
            </SyntaxHighlighter>
          );
        },
        a({ children, href }) {
          return (
            <a
              href={href}
              className="text-cold underline"
              target="_blank"
              rel="noreferrer"
            >
              {children}
            </a>
          );
        },
        table({ children }) {
          return (
            <table className="border-collapse border border-border my-2 text-sm">
              {children}
            </table>
          );
        },
        th({ children }) {
          return <th className="border border-border px-2 py-1 bg-surface">{children}</th>;
        },
        td({ children }) {
          return <td className="border border-border px-2 py-1">{children}</td>;
        },
        ul({ children }) {
          return <ul className="list-disc ml-5 my-1">{children}</ul>;
        },
        ol({ children }) {
          return <ol className="list-decimal ml-5 my-1">{children}</ol>;
        },
      }}
    >
      {children}
    </ReactMarkdown>
  );
}
