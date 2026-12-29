import type { ColumnMeta, DatabaseKind, DbValue } from "../types/panedb";
import { formatDbValue } from "../types/panedb";

function quoteSqlLiteral(val: DbValue): string {
  if (val.t === "null") return "NULL";
  if (val.t === "bool") return val.v ? "TRUE" : "FALSE";
  if (val.t === "int" || val.t === "u_int" || val.t === "decimal") return val.v;
  if (val.t === "float") return String(val.v);
  const raw = formatDbValue(val);
  return `'${raw.replace(/'/g, "''")}'`;
}

function quoteIdent(kind: DatabaseKind, name: string): string {
  if (kind === "my_sql") return `\`${name.replace(/`/g, "``")}\``;
  if (kind === "sql_server") return `[${name.replace(/\]/g, "]]")}]`;
  return `"${name.replace(/"/g, '""')}"`;
}

export function formatSqlInList(values: DbValue[]): string {
  const unique: string[] = [];
  const seen = new Set<string>();
  for (const val of values) {
    if (val.t === "null") continue;
    const lit = quoteSqlLiteral(val);
    if (!seen.has(lit)) {
      seen.add(lit);
      unique.push(lit);
    }
  }
  return `(${unique.join(", ")})`;
}

export function formatMarkdownTable(columns: ColumnMeta[], rows: DbValue[][]): string {
  const esc = (s: string) => s.replace(/\|/g, "\\|").replace(/\r?\n/g, " ");
  const header = `| ${columns.map((c) => esc(c.name)).join(" | ")} |`;
  const sep = `| ${columns.map(() => "---").join(" | ")} |`;
  const body = rows.map(
    (row) => `| ${columns.map((_, i) => esc(formatDbValue(row[i]))).join(" | ")} |`,
  );
  return [header, sep, ...body].join("\n");
}

export function formatJsonArray(columns: ColumnMeta[], rows: DbValue[][]): string {
  const objs = rows.map((row) => {
    const obj: Record<string, unknown> = {};
    columns.forEach((col, i) => {
      const cell = row[i];
      if (!cell || cell.t === "null") {
        obj[col.name] = null;
      } else if (cell.t === "bool" || cell.t === "float") {
        obj[col.name] = cell.v;
      } else if (cell.t === "json") {
        try {
          obj[col.name] = JSON.parse(cell.v);
        } catch {
          obj[col.name] = cell.v;
        }
      } else {
        obj[col.name] = formatDbValue(cell);
      }
    });
    return obj;
  });
  return JSON.stringify(objs, null, 2);
}

export function formatInsertStatements(
  kind: DatabaseKind,
  schema: string | null,
  table: string,
  columns: ColumnMeta[],
  rows: DbValue[][],
): string {
  const qualified = schema
    ? `${quoteIdent(kind, schema)}.${quoteIdent(kind, table)}`
    : quoteIdent(kind, table);
  const colList = columns.map((c) => quoteIdent(kind, c.name)).join(", ");
  return rows
    .map((row) => {
      const vals = columns.map((_, i) => quoteSqlLiteral(row[i] ?? { t: "null" })).join(", ");
      return `INSERT INTO ${qualified} (${colList}) VALUES (${vals});`;
    })
    .join("\n");
}

export function formatTsv(columns: ColumnMeta[], rows: DbValue[][]): string {
  const clean = (s: string) => s.replace(/\t/g, " ").replace(/\r?\n/g, " ");
  const head = columns.map((c) => clean(c.name)).join("\t");
  const lines = rows.map((row) =>
    columns.map((_, i) => clean(formatDbValue(row[i]))).join("\t"),
  );
  return [head, ...lines].join("\n");
}

export async function copyTextToClipboard(text: string): Promise<void> {
  await navigator.clipboard.writeText(text);
}
