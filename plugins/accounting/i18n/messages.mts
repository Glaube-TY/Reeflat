import english from './en.json' with {type: 'json'};
import chinese from './zh.json' with {type: 'json'};
import {createMessages, type TranslatorFor} from '../../../sdk/plugin/i18n.mjs';

export type MessageKey = keyof typeof english;
export type Translator = TranslatorFor<MessageKey>;
export const {translate} = createMessages(english, chinese);
