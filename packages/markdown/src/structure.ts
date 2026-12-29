import MarkdownIt from 'markdown-it';
import {imageSyntax} from './image-format.ts';
import {wikilinks} from './wikilinks.ts';

export const structureParser=new MarkdownIt({html:false,maxNesting:32}).use(wikilinks).use(imageSyntax);
export {markdownHeadings,type Heading} from "./headings.ts";
