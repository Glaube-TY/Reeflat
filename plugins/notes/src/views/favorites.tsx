import type {ViewProps} from "../../../../apps/ui/PluginView";
import {DatedNotes} from "./recent";

export function FavoriteNotes(p:ViewProps){return DatedNotes(p,"favorite");}
