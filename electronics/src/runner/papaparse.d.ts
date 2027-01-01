// The slice of papaparse (which ships no types) that bom.ts and supplier.ts use.
declare module "papaparse" {
  const Papa: {
    parse<T = Record<string, string>>(text: string, config: { header?: boolean; skipEmptyLines?: boolean }): { data: T[]; errors: unknown[]; meta: { fields?: string[] } };
    unparse(rows: unknown[], config: { quotes?: boolean; newline?: string }): string;
  };
  export default Papa;
}
