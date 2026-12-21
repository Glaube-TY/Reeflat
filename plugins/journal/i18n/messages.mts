import english from './en.json' with {type: 'json'};
import chinese from './zh.json' with {type: 'json'};
import {createMessages, type TranslatorFor} from '../../../sdk/plugin/i18n.mjs';

export type Translator = TranslatorFor<keyof typeof english>;
export const {translate} = createMessages(english, chinese);
