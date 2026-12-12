import { useState, useMemo, useRef, useEffect } from "react";
import { Copy, Check } from "lucide-react";
import { cn } from "@/lib/utils";

interface SqlBlockProps {
  sql: string;
  className?: string;
  /** Wrap long lines instead of scrolling sideways. */
  wrap?: boolean;
}

// Simple SQL syntax highlighting — keywords, strings, numbers
const SQL_KEYWORDS = new Set([
  "SELECT", "FROM", "WHERE", "AND", "OR", "NOT", "IN", "LIKE", "BETWEEN",
  "ORDER", "BY", "ASC", "DESC", "LIMIT", "OFFSET", "AS", "ON", "JOIN",
  "LEFT", "RIGHT", "INNER", "OUTER", "CROSS", "FULL", "GROUP", "HAVING",
  "COUNT", "SUM", "AVG", "MIN", "MAX", "CASE", "WHEN", "THEN", "ELSE",
  "END", "IS", "NULL", "DISTINCT", "ALL", "UNION", "EXCEPT", "INTERSECT",
  "EXISTS", "CAST", "COALESCE", "NULLIF", "TRUE", "FALSE",
]);

function tokenizeSql(sql: string): Array<{ text: string; type: "keyword" | "string" | "number" | "comment" | "plain" | "operator" }> {
  const tokens: Array<{ text: string; type: "keyword" | "string" | "number" | "comment" | "plain" | "operator" }> = [];
  // Split by word boundaries, strings, and comments
  const re = /('(?:[^'\\]|\\.)*'|"(?:[^"\\]|\\.)*"|--.*$|\/\*[\s\S]*?\*\/|\b\d+(?:\.\d+)?\b|\b\w+\b|[^\w\s]+|\s+)/gm;
  let match;
  while ((match = re.exec(sql)) !== null) {
    const text = match[0];
    if (text.startsWith("'") || text.startsWith('"')) {
      tokens.push({ text, type: "string" });
    } else if (text.startsWith("--") || text.startsWith("/*")) {
      tokens.push({ text, type: "comment" });
    } else if (/^\d+(\.\d+)?$/.test(text)) {
      tokens.push({ text, type: "number" });
    } else if (/^\s+$/.test(text)) {
      tokens.push({ text, type: "plain" });
    } else if (SQL_KEYWORDS.has(text.toUpperCase())) {
      tokens.push({ text, type: "keyword" });
    } else if (/^[^\w\s]+$/.test(text)) {
      tokens.push({ text, type: "operator" });
    } else {
      tokens.push({ text, type: "plain" });
    }
  }
  return tokens;
}

export function SqlBlock({ sql, className, wrap = false }: SqlBlockProps) {
  const [copied, setCopied] = useState(false);
  const timeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const tokens = useMemo(() => tokenizeSql(sql), [sql]);

  useEffect(() => {
    return () => {
      if (timeoutRef.current) clearTimeout(timeoutRef.current);
    };
  }, []);

  const handleCopy = async () => {
    let success = false;
    try {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(sql);
        success = true;
      } else {
        // Fallback for non-secure contexts or unsupported clipboard API
        const textArea = document.createElement("textarea");
        textArea.value = sql;
        textArea.style.position = "fixed";
        textArea.style.left = "-999999px";
        textArea.style.top = "-999999px";
        document.body.appendChild(textArea);
        textArea.focus();
        textArea.select();
        success = document.execCommand("copy");
        textArea.remove();
      }
    } catch {
      success = false;
    }

    if (success) {
      if (timeoutRef.current) clearTimeout(timeoutRef.current);
      setCopied(true);
      timeoutRef.current = setTimeout(() => setCopied(false), 2000);
    }
  };

  return (
    <div
      className={cn(
        "relative rounded-xl bg-background border border-border overflow-hidden font-mono text-sm leading-relaxed",
        className
      )}
    >
      {/* Header */}
      <div className="flex items-center justify-between px-4 py-2 border-b border-border bg-card/50">
        <span className="text-xs font-medium text-violet-400 uppercase tracking-wider">SQL</span>
        <button
          type="button"
          onClick={handleCopy}
          aria-label={copied ? "Copied SQL query to clipboard" : "Copy SQL query"}
          title={copied ? "Copied!" : "Copy SQL"}
          className="flex items-center gap-1.5 px-2 py-1 text-xs text-zinc-400 hover:text-zinc-200 hover:bg-white/[0.06] rounded transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-violet-500"
        >
          {copied ? (
            <>
              <Check className="w-3.5 h-3.5 text-emerald-400" />
              <span className="text-[11px] text-emerald-400 font-sans font-medium">Copied!</span>
            </>
          ) : (
            <>
              <Copy className="w-3.5 h-3.5" />
              <span className="text-[11px] font-sans font-medium">Copy</span>
            </>
          )}
        </button>
      </div>

      {/* Code */}
      <pre
        className={cn(
          "p-4 text-[13px] leading-[1.6]",
          wrap ? "whitespace-pre-wrap break-words" : "overflow-x-auto"
        )}
      >
        <code>
          {tokens.map((token, i) => {
            switch (token.type) {
              case "keyword":
                return <span key={i} className="text-violet-400">{token.text}</span>;
              case "string":
                return <span key={i} className="text-amber-300/90">{token.text}</span>;
              case "number":
                return <span key={i} className="text-emerald-400">{token.text}</span>;
              case "comment":
                return <span key={i} className="text-zinc-600 italic">{token.text}</span>;
              case "operator":
                return <span key={i} className="text-zinc-400">{token.text}</span>;
              default:
                return <span key={i} className="text-zinc-200">{token.text}</span>;
            }
          })}
        </code>
      </pre>
    </div>
  );
}
