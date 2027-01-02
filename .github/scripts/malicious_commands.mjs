// BlueCaster: recognises commands that download code and run it, in the
// forms used by malware posted to issues, pull requests and discussions.

const FETCH = String.raw`(?:\b(?:irm|iwr|curl|wget|invoke-restmethod|invoke-webrequest|start-bitstransfer)\b|\bdownload(?:string|file|data)\b|\bnet\.(?:webclient|http)\b)`;
const RUN = String.raw`(?:\b(?:iex|invoke-expression)\b|\[scriptblock\]\s*::\s*create)`;
const SHELL = String.raw`(?:[\w./~-]*/)?(?:(?:ba|z|da|k|fi)?sh|python[\d.]*|node|perl|ruby|php|cmd|powershell|pwsh)(?:\.exe)?\b`;
const PROGRAM = String.raw`[^\s"']{1,200}\.(?:exe|msi|bat|cmd|ps1|vbs|js|hta|scr|dll)\b`;
const POWERSHELL = String.raw`\b(?:powershell|pwsh)(?:\.exe)?\b`;

const near = (a, b) => new RegExp(`${a}[^]{0,300}?${b}|${b}[^]{0,300}?${a}`);

const RULES = [
  ["download-and-run", near(FETCH, RUN)],
  ["download-to-shell", new RegExp(String.raw`\b(?:curl|wget|irm|iwr)\b[^\n]{0,500}?\|\s*(?:sudo\s+(?:-\S+\s+)*)?${SHELL}`)],
  ["shell-runs-download", new RegExp(String.raw`\b(?:(?:ba|z|da|k)?sh|eval|source)\b[^\n|]{0,40}?[<$]\(\s*(?:curl|wget)\b`)],
  ["download-then-start", new RegExp(String.raw`${FETCH}[^]{0,300}?(?:\b(?:start-process|saps|invoke-item)\b|\bstart\s+(?:""\s+)?["']?${PROGRAM})`)],
  ["encoded-powershell", new RegExp(String.raw`${POWERSHELL}[^\n]{0,200}?\s[-/]e(?:c|n[a-z]*)?\s+["']?[a-z0-9+/=]{20}`)],
  ["encoded-run", near(String.raw`\bfrombase64string\b`, RUN)],
  ["script-host-address", /\bmshta(?:\.exe)?\s+["']?(?:https?:|javascript:|vbscript:|\\\\)/],
  ["certutil", /\bcertutil(?:\.exe)?\b[^\n]{0,100}?[-/]urlcache\b/],
  ["bitsadmin", /\bbitsadmin(?:\.exe)?\b[^\n]{0,100}?\/transfer\b/],
  ["regsvr32", /\bregsvr32(?:\.exe)?\b[^\n]{0,100}?\/i:["']?https?:/],
  ["msiexec", /\bmsiexec(?:\.exe)?\b[^\n]{0,100}?\s[-/](?:i|package)\s*["']?https?:/],
  ["rundll32", /\brundll32(?:\.exe)?\s+["']?(?:javascript:|\\\\)/],
  // The command name itself is put together from pieces or looked up
  ["hidden-command-name", /[&.]\s*\(\s*(?:["'][^"'\n]{0,100}\{\d+\}[^\n]{0,200}?["']\s*-f\b|(?:gcm|get-command)\s+["']?[\w-]*[*?])/],
];

const ENTITIES = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " ", lpar: "(", rpar: ")", vert: "|" };

const codePoint = (n) => (n > 0 && n <= 0x10ffff ? String.fromCodePoint(n) : "");

/** Undoes the usual ways of splitting a word so that a plain search misses it. */
function normalize(text) {
  return text
    .replace(/&#x([0-9a-f]{1,6});/gi, (_, n) => codePoint(parseInt(n, 16)))
    .replace(/&#(\d{1,7});/g, (_, n) => codePoint(Number(n)))
    .replace(/&([a-z]{1,10});/gi, (all, name) => ENTITIES[name.toLowerCase()] ?? all)
    .normalize("NFKC")
    .replace(/[\p{Cf}\p{Mn}`^]/gu, "")
    .replace(/[‘’]/g, "'")
    .replace(/[“”]/g, '"')
    .replace(/(["'])\s{0,20}\+\s{0,20}\1/g, "")
    .toLowerCase();
}

/** The name of the first rule the text matches, or null. */
export function findMaliciousCommand(text) {
  const plain = normalize(text ?? "");
  // Tags can split a word as well, but <https://...> is an address: try both
  const untagged = plain.replace(/<!--[^]{0,2000}?-->|<\/?[a-z][^<>]{0,300}>/g, "");
  for (const [name, rule] of RULES) {
    if (rule.test(plain) || rule.test(untagged)) return name;
  }
  return null;
}
