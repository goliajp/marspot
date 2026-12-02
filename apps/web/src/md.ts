// a small markdown subset, built as DOM nodes and never as HTML text:
// what an agent writes can carry pages it fetched, so nothing here is
// ever parsed as markup. fenced code, paragraphs, `- ` lists,
// `code` and **bold**.

function inline(parent: HTMLElement, text: string): void {
  const parts = text.split(/(`[^`\n]+`|\*\*[^*\n]+\*\*)/);
  for (const p of parts) {
    if (p.length > 2 && p.startsWith("`") && p.endsWith("`")) {
      const c = document.createElement("code");
      c.textContent = p.slice(1, -1);
      parent.append(c);
    } else if (p.length > 4 && p.startsWith("**") && p.endsWith("**")) {
      const b = document.createElement("strong");
      b.textContent = p.slice(2, -2);
      parent.append(b);
    } else if (p) {
      parent.append(p);
    }
  }
}

function paragraph(out: HTMLElement, lines: string[]): void {
  if (lines.length === 0) return;
  if (lines.every((l) => /^\s*[-*] /.test(l))) {
    const ul = document.createElement("ul");
    for (const l of lines) {
      const li = document.createElement("li");
      inline(li, l.replace(/^\s*[-*] /, ""));
      ul.append(li);
    }
    out.append(ul);
    return;
  }
  const p = document.createElement("p");
  lines.forEach((l, i) => {
    if (i > 0) p.append(document.createElement("br"));
    inline(p, l);
  });
  out.append(p);
}

export function markdown(out: HTMLElement, text: string): void {
  let para: string[] = [];
  let fence: string[] | null = null;
  for (const line of text.split("\n")) {
    if (line.startsWith("```")) {
      if (fence) {
        const pre = document.createElement("pre");
        pre.textContent = fence.join("\n");
        out.append(pre);
        fence = null;
      } else {
        paragraph(out, para);
        para = [];
        fence = [];
      }
    } else if (fence) {
      fence.push(line);
    } else if (line.trim() === "") {
      paragraph(out, para);
      para = [];
    } else {
      para.push(line);
    }
  }
  if (fence) {
    const pre = document.createElement("pre");
    pre.textContent = fence.join("\n");
    out.append(pre);
  }
  paragraph(out, para);
}
