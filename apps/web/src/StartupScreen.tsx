import type {ReactNode} from 'react';
import './startup.css';

export function StartupScreen({children,busy=true}:{children:ReactNode;busy?:boolean}){
 return <main data-rf-part="startup" aria-busy={busy}><h1>Reeflat</h1>{busy&&<span data-rf-ui="spinner" aria-hidden="true"/>}{children}</main>;
}
