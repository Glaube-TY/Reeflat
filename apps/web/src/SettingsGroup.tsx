import type {ReactNode} from 'react';
import './settings.css';

export function SettingsGroup({title,summary,children}:{title:string;summary?:string;children:ReactNode}){
 return <section aria-label={title}>
  <h2 data-rf-part="settings-group-label">{title}{summary&&<span>{summary}</span>}</h2>
  <div data-rf-part="settings-card">{children}</div>
 </section>;
}
