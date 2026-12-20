export type MarkdownEditorProfile = "full" | "compact" | "input";
export type EditorMode = "source" | "live" | "preview" | "split";
export interface MarkdownEditorOptions {
  readonly mode?: EditorMode;
  readonly toolbar?: boolean;
  readonly placeholder?: string;
}
