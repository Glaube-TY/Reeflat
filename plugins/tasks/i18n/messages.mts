import english from './en.json' with {type: 'json'};
import chinese from './zh.json' with {type: 'json'};
import {createMessages} from '../../../sdk/plugin/i18n.mjs';

export type MessageKey = keyof typeof english;
export const {translate, localizedLabels} = createMessages(english, chinese);
