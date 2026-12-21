import english from './en.json' with {type: 'json'};
import chinese from './zh.json' with {type: 'json'};
import {createMessages} from '../../../sdk/plugin/i18n.mjs';

export type Translator = (key:keyof typeof english,parameters?:readonly unknown[])=>string;
export const {translate} = createMessages(english, chinese);
