import {moods, type Entry, type Mood, type Translate} from './client';

const moodOptions = Object.keys(moods) as Mood[];

export const latestEntryFirst = (left: Entry, right: Entry) => right.minutes - left.minutes || right.entryId.localeCompare(left.entryId);

export function dominantMood(entries: readonly Entry[]) {
 const counts = new Map<Mood, number>();
 for (const {mood} of entries) if (mood) counts.set(mood, (counts.get(mood) ?? 0) + 1);
 let winner: Entry | undefined;
 let highest = 0;
 for (const entry of entries) {
  if (!entry.mood) continue;
  const count = counts.get(entry.mood)!;
  if (!winner || count > highest || count === highest && latestEntryFirst(entry, winner) < 0) {
   winner = entry;
   highest = count;
  }
 }
 return winner?.mood ?? null;
}

export function moodSequence(entries: readonly Entry[]) {
 const chronological = [...entries].sort((left, right) => latestEntryFirst(right, left)).flatMap(entry => entry.mood ? [entry.mood] : []);
 return chronological.filter((mood, index) => mood !== chronological[index - 1]);
}

export const moodLabel = (mood: Mood, t: Translate) => t(moods[mood]);

export function MoodDot({mood}: {mood: Mood | null}) {
 return <span className="journal-mood-dot" data-mood={mood ?? undefined} aria-hidden="true"/>;
}

export function MoodPicker({value, onChange, t, disabled, filter}: {
 value: Mood | null; onChange: (mood: Mood | null) => void; t: Translate; disabled?: boolean; filter?: boolean;
}) {
 return <div className={filter ? 'journal-mood-filter' : 'journal-mood-picker'} role="group" aria-label={t("journal.mood")}>
  {filter && <button type="button" data-rf-variant="ghost" aria-pressed={value === null} onClick={() => onChange(null)}>{t("journal.allMoods")}</button>}
  {moodOptions.map(mood => <button key={mood} type="button" data-rf-variant="ghost" data-mood={mood} aria-pressed={value === mood}
   disabled={disabled} onClick={() => onChange(value === mood ? null : mood)}>
   <MoodDot mood={mood}/>{moodLabel(mood, t)}
  </button>)}
 </div>;
}
