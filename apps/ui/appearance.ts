import rules from "./kestrel-rules.json";
import { icons } from "./icons";
import { light } from "./kestrel";
import { preferredLanguage, type LanguagePreference } from "./language";

export type Mode = "system" | "light" | "dark";
type Token = keyof typeof light;
type Icon = keyof typeof icons;
export type IconAsset = (typeof icons)[Icon];
export interface ThemePackage {
  key: string;
  installationId: string;
  revision: string;
  installed: boolean;
  enabled: boolean;
  registered: boolean;
  issue?: string;
  available?: boolean;
  load(mode?:Mode, system?:"light"|"dark"): Promise<{ style?: Partial<Record<Token,string>>; icons?: Partial<Record<Icon,IconAsset>> }>;
}
export const defaultTheme = "reeflat-default";
export const builtinTheme = { key: "kestrel-web", minAppVersion: "0.0.1" } as const;
const keys = new Set(Object.keys(light));
const color = (value: number) => Math.round(value).toString(16).padStart(2,"0");

export function resolveTokens(mode: Mode, system: "light" | "dark", overrides: Partial<Record<Token,string>> = {}) {
  const inputs = new Map<string,string>();
  for (const rule of rules) {
    if (rule.media && rule.media !== system) continue;
    if (rule.selector === ":where(:root[data-rf-mode=dark])" && mode !== "dark") continue;
    if (rule.selector === ":where(:root:not([data-rf-mode=light]))" && mode === "light") continue;
    for (const [key,expression] of rule.declarations) inputs.set(key,expression);
  }
  const accepted = new Map(inputs);
  for (const [key,expression] of Object.entries(overrides)) {
    if (keys.has(key) && typeof expression === "string" && expression.length > 0 && expression.length <= 2048 && !/[{};\x00-\x1f]/.test(expression) && !/(?:url|expression|attr)\s*\(/i.test(expression)) accepted.set(key,expression);
  }
  function evaluate(key: string, stack: Set<string>): string {
    if (!accepted.has(key) || stack.has(key)) throw new Error("unresolved_theme_token");
    const expression = accepted.get(key)!;
    const next = new Set(stack).add(key);
    const result = expression.replace(/var\(--rf-([\w-]+)\)/g, (_,dependency:string) => evaluate(dependency,next))
      .replace(/calc\(([\d.]+)px ([+*/]) ([\d.]+)(?:px)?\)/g, (_,first:string,op:string,second:string) => String(op === "+" ? +first + +second : op === "*" ? +first * +second : +first / +second) + "px")
      .replace(/rgb\((\d+) (\d+) (\d+) \/ ([\d.]+)%\)/g, (_,r:string,g:string,b:string,a:string) => "#" + color(+r) + color(+g) + color(+b) + color(+a*255/100))
      .replace(/color-mix\(in srgb,(#[0-9a-fA-F]{6}) (\d+)%,transparent\)/g, (_,rgb:string,a:string) => rgb + color(+a*255/100));
    if (/(?:var|calc|rgb|color-mix)\(|(?:Infinity|NaN)px/.test(result)) throw new Error("unresolved_theme_token");
    return result;
  }
  for (const [key] of Object.entries(overrides)) {
    if (accepted.get(key) === inputs.get(key)) continue;
    try {
      const resolved = evaluate(key,new Set());
      const original = light[key as Token];
      if (original?.startsWith("#") && !/^#(?:[\da-fA-F]{3,4}|[\da-fA-F]{6}|[\da-fA-F]{8})$/.test(resolved)) throw new Error("invalid_theme_color");
      if (/^-?[\d.]+px$/.test(original) && !/^-?[\d.]+px$/.test(resolved)) throw new Error("invalid_theme_length");
    } catch {
      if (inputs.has(key)) accepted.set(key,inputs.get(key)!); else accepted.delete(key);
    }
  }
  const tokens = {} as Record<Token,string>;
  for (const key of inputs.keys()) tokens[key as Token] = evaluate(key,new Set());
  return tokens;
}

export function themeSession(publish: (snapshot: ReturnType<typeof compose>) => void) {
  let epoch = 0, identity = "";
  return async (selected:string, packages: readonly ThemePackage[], mode:Mode, system:"light"|"dark", safeMode:boolean) => {
    const current = selected !== defaultTheme && !safeMode ? packages.find(row => row.key === selected && row.installed && row.enabled && row.registered && row.available !== false && !row.issue) : undefined;
    const next=JSON.stringify([selected,current?.installationId,current?.revision,mode,system,safeMode]);
    if(next===identity)return;
    identity=next;
    const revision=++epoch;
    try {
      const assets = await current?.load(mode,system);
      const snapshot = compose(selected,mode,system,current,assets);
      if (revision === epoch) publish(snapshot);
    } catch {
      if (revision === epoch) {identity="";publish(compose(selected,mode,system));}
    }
  };
}

function compose(selected:string, mode:Mode, system:"light"|"dark", current?:ThemePackage, assets?:Awaited<ReturnType<ThemePackage["load"]>>) {
  const semantic = { ...icons };
  if (assets?.icons) {
    for (const key of Object.keys(icons) as Icon[]) {
      const candidate = assets.icons[key];
      if (candidate && typeof candidate === "object" && candidate.url) semantic[key] = candidate;
    }
  }
  return { selected, resolved: current?.key ?? builtinTheme.key, installation: current?.installationId, revision: current?.revision, tokens: resolveTokens(mode,system,assets?.style), icons: semantic };
}

export interface PreferenceStore {
  read(scope:string, key:string): Promise<string | undefined>;
  write(scope:string, key:string, value:string): Promise<void>;
}
export async function appearancePreferences(store:PreferenceStore, source:string, locales:readonly string[]) {
  const key = (await store.read("shared","globalThemeKey")) ?? defaultTheme;
  const mode = await store.read(source,"reeflat.appearanceMode");
  const preference = await store.read(source,"language");
  return { key, mode:mode === "dark" || mode === "light" ? mode : "system" as Mode,
    language: preferredLanguage(preference === "zh" || preference === "en" ? preference : "system" as LanguagePreference,locales) };
}
