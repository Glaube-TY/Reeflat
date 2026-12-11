import {useState} from 'react';
import {type Translate} from './client';

const prompts = [
 "journal.whatMadeYouPauseToday",
 "journal.whatSmallThingDidYouDoToday",
 "journal.whatDidYouLearnToday",
 "journal.whichConversationWouldYouKeep",
 "journal.whatSurprisedYouToday",
 "journal.whatHelpedYouUnwindToday",
 "journal.whatWouldYouMakeTimeForTomorrow",
] as const;

export function Templates({t, onInsert, expanded = false}: {t: Translate; onInsert: (text: string) => void; expanded?: boolean}) {
 const [question, setQuestion] = useState(() => Math.floor(Math.random() * prompts.length));
 const prompt = t(prompts[question]);
 const options = [
  [t("journal.freeWriting"), ''],
  [t("journal.threeSmallThings"), t("journal.threeSmallThingsToday") + '\n1. \n2. \n3. \n'],
  [t("journal.dailyReview"), t("journal.whatWentWellWhatCouldImproveTomorrowS")],
  [t("journal.oneQuestion"), '> ' + prompt + '\n\n'],
 ];
 return <div className="journal-template-panel" data-expanded={expanded}>
  {expanded && <div className="journal-template-question">
   <span>{prompt}</span><button type="button" data-rf-variant="text" onClick={() => setQuestion(index => (index + 1) % prompts.length)}>{t("journal.nextQuestion")}</button>
  </div>}
  <div className="journal-templates" role="group" aria-label={t("journal.writingTemplates")}>
   {options.map(([label, text]) => <button key={label} type="button" data-rf-variant="ghost" onClick={() => onInsert(text)}>{label}</button>)}
  </div>
 </div>;
}
