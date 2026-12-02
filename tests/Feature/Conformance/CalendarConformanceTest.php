<?php

namespace Tests\Feature\Conformance;

use App\Domain\Calendar\Application\ManageCalendarEvents;
use App\Http\Controllers\Api\CalendarFeedController;
use App\Models\CalendarEvent;
use App\Models\CalendarEventAttendee;
use App\Models\CalendarFeed;
use App\Models\User;
use App\Models\Workspace;
use Carbon\Carbon;
use Cron\CronExpression;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Tests\TestCase;

/**
 * Records and verifies the calendar conformance fixtures.
 *
 * The fixtures under tests/conformance/calendar are produced by the real PHP calendar code:
 * `Cron\CronExpression` (the recurrence engine behind every recurring event),
 * `ManageCalendarEvents::list()`/`exportIcs()`, the public feed controller and
 * `importIcsContent()`. The Rust `calendar` crate replays the same files unchanged, so the
 * two implementations must agree on every byte. See the README there for the formats.
 *
 * By default the test recomputes every fixture and fails on the slightest drift, which keeps
 * the files honest when PHP, Carbon or the cron library change underneath the code. To
 * re-record after an intended change run `CALENDAR_CONFORMANCE_RECORD=1 php artisan test
 * --filter=CalendarConformance` and review the diff.
 */
class CalendarConformanceTest extends TestCase
{
    use RefreshDatabase;

    /** Environment variable that switches the test from verifying to recording. */
    private const RECORD = 'CALENDAR_CONFORMANCE_RECORD';

    /** Where the fixtures live, relative to this file. */
    private const DIRECTORY = __DIR__.'/../../conformance/calendar';

    /** Running number that makes event ids unique across every case. */
    private int $idSequence = 0;

    public function test_calendar_conformance_fixtures_match_php(): void
    {
        $record = getenv(self::RECORD) === '1';

        foreach ($this->generate() as $name => $document) {
            $path = self::DIRECTORY."/{$name}.json";
            $json = self::encode($document);

            if ($record) {
                file_put_contents($path, $json);
                $this->assertFileExists($path);

                continue;
            }

            $this->assertFileExists($path, "Missing {$name}.json; record it with ".self::RECORD.'=1.');
            $this->assertSame(
                file_get_contents($path),
                $json,
                "{$name}.json drifted from what the PHP calendar code produces. If the change is intended, re-record it with: ".self::RECORD.'=1 php artisan test --filter=CalendarConformance',
            );
        }
    }

    /** @return iterable<string, array<string, mixed>> */
    private function generate(): iterable
    {
        yield 'cron-next-run' => $this->cronDocument();
        yield 'expansion' => $this->expansionDocument();
        yield 'ics-export' => $this->exportDocument();
        yield 'ics-feed' => $this->feedDocument();
        yield 'ics-import' => $this->importDocument();
    }

    // ---------------------------------------------------------------- cron rules

    /**
     * `Cron\CronExpression` is asked for the next run date from a series of instants per
     * zone, then again one real minute after the run it returned (how the calendar code
     * advances its cursor). The points cluster around each zone's 2026 transitions so the
     * library's daylight-saving heuristics are covered.
     *
     * @return array{format: string, description: string, cases: list<array<string, mixed>>}
     */
    private function cronDocument(): array
    {
        $expressions = [
            '* * * * *', '0 0 * * *', '0 9 * * *', '0 9 * * 1', '*/15 * * * *', '30 */2 * * *', '0 0 1 * *',
            '0 0 L * *', '0 0 15W * *', '0 0 * * 5-0', '0 12 * * 5#3', '0 0 1 * 1', '0 2 * * *', '*/70 * * * *',
            '@weekly', '0 0 * * SATL',
        ];
        $suspectedInvalid = [
            '* * * *', '* * * * * *', '0 0 * * * 2026', '60 * * * *', '* 24 * * *', '0 0 32 * *', '0 0 0 * *',
            '0 0 * 13 *', '0 0 * 0 *', '* * * * 8', '? * * * *', '* ? * * *', '* * ? * ?', '*/0 * * * *',
            '5/2 * * * *', '1-60 * * * *', '*/2.5 * * * *', '0 0 * * MON#6', '0 0 15,16W * *', '0 0 W * *',
            '0 0 * * 5-', '0 0 * * 5--7', '0 0 * * 1-5/', '*/-2 * * * *', '', '0 0 * * mon', '0 0 * * 1L#1',
        ];

        $cases = [];
        // Expressions PHP is expected to reject, asked once each; the fixture records what
        // PHP really decides.
        foreach ($suspectedInvalid as $expression) {
            $cases[] = $this->cronCase($expression, 'UTC', '2026-05-19 09:00:31');
        }

        foreach (['UTC', 'Europe/Amsterdam', 'America/New_York', 'Australia/Lord_Howe'] as $timezone) {
            $zone = new \DateTimeZone($timezone);
            $transitions = array_slice($zone->getTransitions(
                strtotime('2026-01-01 00:00:00 UTC'),
                strtotime('2027-01-01 00:00:00 UTC'),
            ), 1);
            // A month end with seconds, then around every transition: a minute before it, a
            // minute, an hour and 59 minutes after it.
            $points = ['2026-01-31 23:59:31'];
            foreach ($transitions as $transition) {
                foreach ([-60, 60, 3600, 3540] as $offset) {
                    $points[] = (new \DateTime('@'.($transition['ts'] + $offset)))->setTimezone($zone)->format('Y-m-d H:i:s');
                }
            }
            // Either side of a repeated hour can read as the same wall clock; ask once.
            $points = array_values(array_unique($points));

            foreach ($expressions as $expression) {
                foreach ($points as $point) {
                    $cases[] = $this->cronCase($expression, $timezone, $point);
                }
            }
        }

        return [
            'format' => 'opencompany.calendar.cron/v1',
            'description' => 'Cron\CronExpression::getNextRunDate() from instants around the 2026 transitions of four zones.',
            'cases' => $cases,
        ];
    }

    /** @return array<string, mixed> */
    private function cronCase(string $expression, string $timezone, string $point): array
    {
        $zone = new \DateTimeZone($timezone);
        // One second past the point, so the search has a second to drop.
        $cursor = (new \DateTime($point, $zone))->modify('+1 second');
        $case = [
            'expression' => $expression,
            'timezone' => $timezone,
            'after' => $cursor->getTimestamp(),
            'valid' => true,
            'runs' => [],
        ];
        try {
            $cron = new CronExpression($expression);
        } catch (\Throwable) {
            $case['valid'] = false;

            return $case;
        }
        for ($i = 0; $i < 2; $i++) {
            try {
                // The calendar code hands a plain DateTime in the application zone to the library.
                $run = $this->guarded(fn () => $cron->getNextRunDate(clone $cursor));
            } catch (\Throwable $e) {
                $case['runs'][] = get_class($e);
                break;
            }
            $case['runs'][] = [
                $run->format('Y-m-d H:i:s'),
                $run->getOffset(),
                // `setTimezone()` would move the run itself to UTC, and the next search has
                // to start from the zone the run is in.
                (clone $run)->setTimezone(new \DateTimeZone('UTC'))->format('Y-m-d H:i:s'),
            ];
            // The calendar code advances its cursor with Carbon::addMinute(), a DateInterval
            // in time units: exact real time.
            $cursor = (clone $run)->add(new \DateInterval('PT1M'));
        }

        return $case;
    }

    // ---------------------------------------------------------------- event fixtures

    /** @return array<string, mixed> */
    private function expansionDocument(): array
    {
        $cases = [
            [
                'name' => 'singles-only-without-a-window',
                'timezone' => 'UTC',
                'range' => null,
                'events' => [
                    $this->event('01', 'Later event', '2026-05-21 10:00:00', ['endAt' => '2026-05-21 11:00:00']),
                    $this->event('02', 'Earlier event', '2026-05-19 09:00:00', ['endAt' => '2026-05-19 09:30:00']),
                    $this->event('03', 'Daily standup', '2026-05-19 09:00:00', [
                        'endAt' => '2026-05-19 09:30:00', 'recurrenceRule' => '0 9 * * *',
                    ]),
                ],
            ],
            [
                'name' => 'only-a-start-bound-filters-singles-and-never-expands',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-20 00:00:00', 'end' => null],
                'events' => [
                    $this->event('01', 'Before', '2026-05-19 23:59:00'),
                    $this->event('02', 'After', '2026-05-20 00:00:00'),
                    $this->event('03', 'Daily standup', '2026-05-19 09:00:00', ['recurrenceRule' => '0 9 * * *']),
                ],
            ],
            [
                'name' => 'only-an-end-bound-filters-singles',
                'timezone' => 'UTC',
                'range' => ['start' => null, 'end' => '2026-05-19 09:00:00'],
                'events' => [
                    $this->event('01', 'Kept', '2026-05-19 09:00:00'),
                    $this->event('02', 'Dropped', '2026-05-19 09:00:01'),
                ],
            ],
            [
                'name' => 'daily-standup-over-three-days',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-21 00:00:00'],
                'events' => [
                    $this->event('01', 'Daily standup', '2026-05-19 09:00:00', [
                        'endAt' => '2026-05-19 09:30:00', 'recurrenceRule' => '0 9 * * *',
                    ]),
                ],
            ],
            [
                'name' => 'window-starts-before-the-series',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-01 00:00:00', 'end' => '2026-05-26 00:00:00'],
                'events' => [
                    $this->event('01', 'Mondays from the 19th', '2026-05-19 09:00:00', ['recurrenceRule' => '0 9 * * 1']),
                ],
            ],
            [
                'name' => 'recurrence-end-includes-an-occurrence-starting-on-it',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-23 00:00:00'],
                'events' => [
                    $this->event('01', 'Daily until the 20th', '2026-05-19 09:00:00', [
                        'recurrenceRule' => '0 9 * * *', 'recurrenceEnd' => '2026-05-20 09:00:00',
                    ]),
                ],
            ],
            [
                'name' => 'recurrence-end-before-the-window-hides-the-series',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-23 00:00:00'],
                'events' => [
                    $this->event('01', 'Ended last week', '2026-05-11 09:00:00', [
                        'recurrenceRule' => '0 9 * * *', 'recurrenceEnd' => '2026-05-12 09:00:00',
                    ]),
                ],
            ],
            [
                'name' => 'invalid-rule-is-dropped-silently',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-23 00:00:00'],
                'events' => [
                    $this->event('01', 'Nonsense rule', '2026-05-19 09:00:00', ['recurrenceRule' => 'every day']),
                    $this->event('02', 'Empty rule', '2026-05-19 10:00:00', ['recurrenceRule' => '']),
                    $this->event('03', 'Kept single', '2026-05-19 11:00:00'),
                ],
            ],
            [
                'name' => 'every-minute-rule-skips-every-other-minute',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 09:00:00', 'end' => '2026-05-19 09:10:00'],
                'events' => [
                    $this->event('01', 'Every minute', '2026-05-19 09:00:00', ['recurrenceRule' => '* * * * *']),
                ],
            ],
            [
                'name' => 'impossible-rule-yields-nothing',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-01-01 00:00:00', 'end' => '2027-01-01 00:00:00'],
                'events' => [
                    $this->event('01', 'February 31st', '2026-01-01 00:00:00', ['recurrenceRule' => '0 0 31 2 *']),
                ],
            ],
            [
                'name' => 'a-series-yields-at-most-366-occurrences',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-01-01 00:00:00', 'end' => '2027-01-01 00:00:00'],
                'events' => [
                    $this->event('01', 'Every other minute for a year', '2026-01-01 00:00:00', ['recurrenceRule' => '* * * * *']),
                ],
            ],
            [
                'name' => 'all-day-recurring-midnight-rule-without-an-end',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-22 00:00:00'],
                'events' => [
                    $this->event('01', 'Every day, all day', '2026-05-19 00:00:00', [
                        'allDay' => true, 'recurrenceRule' => '0 0 * * *',
                    ]),
                ],
            ],
            [
                'name' => 'duration-is-kept-in-real-seconds',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-21 00:00:00'],
                'events' => [
                    $this->event('01', 'Long standup', '2026-05-19 09:00:00', [
                        'endAt' => '2026-05-19 10:30:00', 'recurrenceRule' => '0 9 * * *',
                    ]),
                ],
            ],
            [
                'name' => 'single-comes-before-an-occurrence-at-the-same-instant',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-20 00:00:00', 'end' => '2026-05-21 00:00:00'],
                'events' => [
                    $this->event('01', 'Daily standup', '2026-05-19 09:00:00', ['recurrenceRule' => '0 9 * * *']),
                    $this->event('02', 'One-off at the same minute', '2026-05-20 09:00:00'),
                ],
            ],
            [
                'name' => 'a-running-event-that-started-before-the-window-is-not-listed',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-20 00:00:00', 'end' => '2026-05-22 00:00:00'],
                'events' => [
                    $this->event('01', 'Started yesterday', '2026-05-19 12:00:00', ['endAt' => '2026-05-20 12:00:00']),
                    $this->event('02', 'Started today', '2026-05-20 08:00:00', ['endAt' => '2026-05-21 08:00:00']),
                ],
            ],
            [
                'name' => 'reversed-window-yields-nothing',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-21 00:00:00', 'end' => '2026-05-19 00:00:00'],
                'events' => [
                    $this->event('01', 'Daily standup', '2026-05-19 09:00:00', ['recurrenceRule' => '0 9 * * *']),
                    $this->event('02', 'Single', '2026-05-20 09:00:00'),
                ],
            ],
            [
                'name' => 'amsterdam-daily-across-spring-forward',
                'timezone' => 'Europe/Amsterdam',
                'range' => ['start' => '2026-03-27 00:00:00', 'end' => '2026-03-31 00:00:00'],
                'events' => [
                    $this->event('01', 'Morning standup', '2026-03-27 09:00:00', [
                        'endAt' => '2026-03-27 09:30:00', 'recurrenceRule' => '0 9 * * *',
                    ]),
                ],
            ],
            [
                'name' => 'amsterdam-daily-across-fall-back',
                'timezone' => 'Europe/Amsterdam',
                'range' => ['start' => '2026-10-23 00:00:00', 'end' => '2026-10-27 00:00:00'],
                'events' => [
                    $this->event('01', 'Morning standup', '2026-10-23 09:00:00', [
                        'endAt' => '2026-10-23 09:30:00', 'recurrenceRule' => '0 9 * * *',
                    ]),
                ],
            ],
            [
                'name' => 'amsterdam-hourly-through-the-spring-gap',
                'timezone' => 'Europe/Amsterdam',
                'range' => ['start' => '2026-03-29 00:00:00', 'end' => '2026-03-30 00:00:00'],
                'events' => [
                    $this->event('01', 'Hourly', '2026-03-28 23:00:00', ['recurrenceRule' => '0 * * * *']),
                ],
            ],
            [
                'name' => 'amsterdam-nightly-at-0230-inside-the-spring-gap',
                'timezone' => 'Europe/Amsterdam',
                'range' => ['start' => '2026-03-28 00:00:00', 'end' => '2026-03-31 00:00:00'],
                'events' => [
                    $this->event('01', 'Does not exist that night', '2026-03-27 02:30:00', ['recurrenceRule' => '30 2 * * *']),
                ],
            ],
            [
                'name' => 'amsterdam-nightly-at-0130-on-the-repeated-hour',
                'timezone' => 'Europe/Amsterdam',
                'range' => ['start' => '2026-10-24 00:00:00', 'end' => '2026-10-27 00:00:00'],
                'events' => [
                    $this->event('01', 'Repeated hour', '2026-10-23 01:30:00', ['recurrenceRule' => '30 1 * * *']),
                ],
            ],
            [
                'name' => 'amsterdam-24h-event-over-spring-forward-keeps-its-real-duration',
                'timezone' => 'Europe/Amsterdam',
                'range' => ['start' => '2026-03-28 00:00:00', 'end' => '2026-03-30 00:00:00'],
                'events' => [
                    $this->event('01', 'Noon to noon', '2026-03-28 12:00:00', [
                        'endAt' => '2026-03-29 12:00:00', 'recurrenceRule' => '0 12 * * *',
                    ]),
                ],
            ],
            [
                'name' => 'amsterdam-24h-event-over-fall-back-keeps-its-real-duration',
                'timezone' => 'Europe/Amsterdam',
                'range' => ['start' => '2026-10-24 00:00:00', 'end' => '2026-10-26 12:00:00'],
                'events' => [
                    $this->event('01', 'Noon to noon', '2026-10-24 12:00:00', [
                        'endAt' => '2026-10-25 12:00:00', 'recurrenceRule' => '0 12 * * *',
                    ]),
                ],
            ],
            [
                'name' => 'amsterdam-wall-clock-start-inside-the-spring-gap',
                'timezone' => 'Europe/Amsterdam',
                'range' => ['start' => '2026-03-28 00:00:00', 'end' => '2026-03-30 00:00:00'],
                'events' => [
                    $this->event('01', 'Stored in the gap', '2026-03-29 02:30:00', ['endAt' => '2026-03-29 03:30:00']),
                    $this->event('02', 'Stored on the repeated hour', '2026-10-25 02:30:00'),
                ],
            ],
            [
                'name' => 'new-york-weekdays-across-spring-forward',
                'timezone' => 'America/New_York',
                'range' => ['start' => '2026-03-05 00:00:00', 'end' => '2026-03-12 00:00:00'],
                'events' => [
                    $this->event('01', 'Weekday standup', '2026-03-05 10:00:00', [
                        'endAt' => '2026-03-05 10:15:00', 'recurrenceRule' => '0 10 * * 1-5',
                    ]),
                ],
            ],
            [
                'name' => 'new-york-nightly-across-fall-back',
                'timezone' => 'America/New_York',
                'range' => ['start' => '2026-10-31 00:00:00', 'end' => '2026-11-02 00:00:00'],
                'events' => [
                    $this->event('01', 'Late call', '2026-10-31 01:30:00', ['recurrenceRule' => '30 1 * * *']),
                ],
            ],
            [
                'name' => 'first-of-month-or-monday-union',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-04-28 00:00:00', 'end' => '2026-06-02 00:00:00'],
                'events' => [
                    $this->event('01', 'First of month and Mondays', '2026-04-28 08:00:00', ['recurrenceRule' => '0 8 1 * 1']),
                ],
            ],
            [
                'name' => 'last-day-of-month',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-01-15 00:00:00', 'end' => '2026-04-15 00:00:00'],
                'events' => [
                    $this->event('01', 'Month-end close', '2026-01-15 17:00:00', ['recurrenceRule' => '0 17 L * *']),
                ],
            ],
            [
                'name' => 'nearest-weekday-to-the-15th',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-01-15 00:00:00', 'end' => '2026-04-15 00:00:00'],
                'events' => [
                    $this->event('01', 'Payday', '2026-01-15 09:00:00', ['recurrenceRule' => '0 9 15W * *']),
                ],
            ],
            [
                'name' => 'nearest-weekday-in-a-month-without-that-day',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-01-15 00:00:00', 'end' => '2026-04-15 00:00:00'],
                'events' => [
                    $this->event('01', 'No 30th in February', '2026-01-30 09:00:00', ['recurrenceRule' => '0 9 30W * *']),
                ],
            ],
            [
                'name' => 'last-friday-and-third-friday',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-04-01 00:00:00', 'end' => '2026-06-01 00:00:00'],
                'events' => [
                    $this->event('01', 'Last Friday', '2026-04-01 16:00:00', ['recurrenceRule' => '0 16 * * 5L']),
                    $this->event('02', 'Third Friday', '2026-04-01 12:00:00', ['recurrenceRule' => '0 12 * * FRI#3']),
                ],
            ],
            [
                'name' => 'alias-and-legacy-notation',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-17 00:00:00', 'end' => '2026-06-01 00:00:00'],
                'events' => [
                    $this->event('01', 'Weekly alias', '2026-05-17 10:00:00', ['recurrenceRule' => '@WEEKLY']),
                    $this->event('02', 'Sunday as 7', '2026-05-17 18:00:00', ['recurrenceRule' => '0 18 * * 7']),
                    $this->event('03', 'Sunday as 0', '2026-05-17 20:00:00', ['recurrenceRule' => '0 20 * * 0']),
                ],
            ],
        ];

        foreach ($cases as &$case) {
            $case['events'] = $this->uniqueIds($case['events']);
            $case['expected'] = $this->inTimezone($case['timezone'], fn () => $this->recordListing($case));
        }

        return [
            'format' => 'opencompany.calendar.expansion/v1',
            'description' => 'ManageCalendarEvents::list() over windows: which occurrences, in which order.',
            'cases' => $cases,
        ];
    }

    /** @return array<string, mixed> */
    private function exportDocument(): array
    {
        // Longer than any folding limit. The title and location columns are `varchar(255)`,
        // so only the description (a text column) carries the whole of it.
        $long = str_repeat('This sentence is far too long for one line of an ICS file and is repeated to prove that nothing folds it. ', 6);
        $longTitle = substr($long, 0, 240);
        $longLocation = substr($long, 0, 200);

        $cases = [
            [
                'name' => 'single-timed-event-in-utc',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-20 00:00:00'],
                'events' => [
                    $this->event('01', 'API planning', '2026-05-19 09:00:00', [
                        'endAt' => '2026-05-19 10:00:00', 'location' => 'Remote',
                        'createdAt' => '2026-05-01 08:15:30', 'updatedAt' => '2026-05-18 17:45:02',
                    ]),
                ],
            ],
            [
                'name' => 'all-day-single-event',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-21 00:00:00'],
                'events' => [
                    $this->event('01', 'Launch day', '2026-05-19', ['allDay' => true, 'endAt' => '2026-05-19 00:00:00']),
                ],
            ],
            [
                'name' => 'multi-day-all-day-event',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-21 00:00:00'],
                'events' => [
                    $this->event('01', 'Offsite', '2026-05-19 00:00:00', [
                        'allDay' => true, 'endAt' => '2026-05-21 00:00:00', 'description' => 'Three days in Utrecht',
                    ]),
                ],
            ],
            [
                'name' => 'unicode-and-special-characters',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-20 00:00:00'],
                'events' => [
                    $this->event('01', 'Team sync: Q3 roadmap, part 2; Zürich ☕ (Café "Déjà vu") \\ backslash', '2026-05-19 09:00:00', [
                        'endAt' => '2026-05-19 10:00:00',
                        'description' => "Line one, with a comma; and a semicolon\nLine two with a \\ backslash and a tab\tkept\n日本語 עברית Ελληνικά — 🚀",
                        'location' => 'Room 1, 2nd floor; Building B (Entrance #3)',
                    ]),
                ],
            ],
            [
                'name' => 'newlines-and-carriage-returns',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-20 00:00:00'],
                'events' => [
                    $this->event('01', "Title\r\nbroken\racross\r\nlines", '2026-05-19 09:00:00', [
                        'description' => "Windows\r\nline\r\nendings\r",
                        'location' => "A\r\nB",
                    ]),
                ],
            ],
            [
                'name' => 'long-lines-are-never-folded',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-20 00:00:00'],
                'events' => [
                    $this->event('01', $longTitle, '2026-05-19 09:00:00', ['description' => $long.$long, 'location' => $longLocation]),
                ],
            ],
            [
                'name' => 'attendees-with-and-without-details',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-20 00:00:00'],
                'events' => [
                    $this->event('01', 'Retro', '2026-05-19 14:00:00', [
                        'attendees' => [
                            ['name' => 'Alice; "Ali", O\'Neill', 'email' => 'alice@example.com'],
                            ['name' => 'Bob \\ Builder', 'email' => null],
                        ],
                    ]),
                ],
            ],
            [
                'name' => 'zero-and-empty-text-are-omitted',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-20 00:00:00'],
                'events' => [
                    $this->event('01', 'Zero description', '2026-05-19 09:00:00', ['description' => '0', 'location' => '0']),
                    $this->event('02', 'Empty text', '2026-05-19 10:00:00', ['description' => '', 'location' => '']),
                    $this->event('03', 'Text zero', '2026-05-19 11:00:00', ['description' => '0.0', 'location' => '00']),
                ],
            ],
            [
                'name' => 'event-without-an-end',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-20 00:00:00'],
                'events' => [
                    $this->event('01', 'No end', '2026-05-19 09:00:00'),
                    $this->event('02', 'All day without an end', '2026-05-19 00:00:00', ['allDay' => true]),
                ],
            ],
            [
                'name' => 'recurring-series-is-one-vevent-per-occurrence',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-21 00:00:00'],
                'events' => [
                    $this->event('01', 'Daily standup', '2026-05-19 09:00:00', [
                        'endAt' => '2026-05-19 09:30:00', 'recurrenceRule' => '0 9 * * *', 'recurrenceEnd' => '2026-05-25 09:00:00',
                    ]),
                ],
            ],
            [
                'name' => 'all-day-recurring-series',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-21 00:00:00'],
                'events' => [
                    $this->event('01', 'Daily all-day', '2026-05-19', [
                        'allDay' => true, 'endAt' => '2026-05-19 00:00:00', 'recurrenceRule' => '0 0 * * *',
                    ]),
                ],
            ],
            [
                'name' => 'timed-events-across-the-amsterdam-transitions',
                'timezone' => 'Europe/Amsterdam',
                'range' => ['start' => '2026-03-28 00:00:00', 'end' => '2026-10-27 00:00:00'],
                'events' => [
                    $this->event('01', 'Before spring forward', '2026-03-28 09:00:00', ['endAt' => '2026-03-28 10:00:00']),
                    $this->event('02', 'After spring forward', '2026-03-29 09:00:00', ['endAt' => '2026-03-30 09:00:00']),
                    $this->event('03', 'After fall back', '2026-10-25 09:00:00', ['endAt' => '2026-10-25 10:00:00']),
                    $this->event('04', 'Dawn on the repeated hour', '2026-10-25 02:30:00', ['endAt' => '2026-10-25 03:30:00']),
                ],
            ],
            [
                'name' => 'all-day-events-across-the-new-york-transitions',
                'timezone' => 'America/New_York',
                'range' => ['start' => '2026-03-07 00:00:00', 'end' => '2026-11-03 00:00:00'],
                'events' => [
                    $this->event('01', 'Over spring forward', '2026-03-07 00:00:00', ['allDay' => true, 'endAt' => '2026-03-09 00:00:00']),
                    $this->event('02', 'Over fall back', '2026-10-31 00:00:00', ['allDay' => true, 'endAt' => '2026-11-01 00:00:00']),
                    $this->event('03', 'Night owl', '2026-11-01 01:30:00', ['endAt' => '2026-11-01 03:30:00']),
                ],
            ],
            [
                'name' => 'without-a-window-every-single-event-is-exported',
                'timezone' => 'UTC',
                'range' => null,
                'events' => [
                    $this->event('01', 'Later', '2027-01-01 10:00:00'),
                    $this->event('02', 'Earlier', '2020-01-01 09:00:00'),
                    $this->event('03', 'Recurring, so not exported', '2026-05-19 09:00:00', ['recurrenceRule' => '0 9 * * *']),
                ],
            ],
            [
                'name' => 'empty-calendar',
                'timezone' => 'UTC',
                'range' => ['start' => '2026-05-19 00:00:00', 'end' => '2026-05-20 00:00:00'],
                'events' => [],
            ],
        ];

        foreach ($cases as &$case) {
            $case['events'] = $this->uniqueIds($case['events']);
            // Occurrences of a series are built with `replicate()`, which drops the row's
            // timestamps, so the export stamps them with the time of the export. Pin it.
            $case['now'] = '2026-05-25 12:00:00';
            $case['expected'] = $this->inTimezone($case['timezone'], function () use ($case): string {
                [$workspace, $user] = $this->seedEvents($case['events']);
                [$start, $end] = $this->bounds($case['range']);
                Carbon::setTestNow(Carbon::parse($case['now']));
                try {
                    return $this->guarded(fn () => app(ManageCalendarEvents::class)->exportIcs($workspace, $start, $end));
                } finally {
                    Carbon::setTestNow();
                }
            });
        }

        return [
            'format' => 'opencompany.calendar.ics-export/v1',
            'description' => 'ManageCalendarEvents::exportIcs() for windows of events, byte for byte.',
            'cases' => $cases,
        ];
    }

    /** @return array<string, mixed> */
    private function feedDocument(): array
    {
        $cases = [
            [
                'name' => 'feed-names-the-calendar-and-covers-its-window',
                'timezone' => 'UTC',
                'now' => '2026-06-15 12:00:00',
                'feedName' => 'Rutger\'s calendar, work; ☕',
                'events' => [
                    $this->event('01', 'Too old (46 days)', '2026-04-30 12:00:00'),
                    $this->event('02', 'Just inside (29 days)', '2026-05-17 13:00:00'),
                    $this->event('03', 'Far ahead (364 days)', '2027-06-14 12:00:00'),
                    $this->event('04', 'Too far ahead (366 days)', '2027-06-16 12:00:00'),
                    $this->event('05', 'Daily standup', '2026-05-01 09:00:00', [
                        'endAt' => '2026-05-01 09:30:00', 'recurrenceRule' => '0 9 * * *', 'recurrenceEnd' => '2026-06-17 09:00:00',
                    ]),
                    $this->event('06', 'Ended series', '2026-04-01 09:00:00', [
                        'recurrenceRule' => '0 9 * * *', 'recurrenceEnd' => '2026-05-01 09:00:00',
                    ]),
                ],
            ],
            [
                'name' => 'feed-without-a-name-is-called-opencompany',
                'timezone' => 'UTC',
                'now' => '2026-06-15 12:00:00',
                'feedName' => null,
                'events' => [
                    $this->event('01', 'All-day launch', '2026-06-20 00:00:00', ['allDay' => true, 'endAt' => '2026-06-21 00:00:00']),
                ],
            ],
            [
                'name' => 'feed-around-the-amsterdam-fall-back',
                'timezone' => 'Europe/Amsterdam',
                'now' => '2026-10-24 09:00:00',
                'feedName' => '',
                'events' => [
                    $this->event('01', 'Daily standup', '2026-10-23 09:00:00', [
                        'endAt' => '2026-10-23 09:30:00', 'recurrenceRule' => '0 9 * * *', 'recurrenceEnd' => '2026-10-27 09:00:00',
                    ]),
                    $this->event('02', 'Nightly in the gap', '2026-10-24 02:30:00', [
                        'recurrenceRule' => '30 2 * * *', 'recurrenceEnd' => '2026-10-27 02:30:00',
                    ]),
                ],
            ],
        ];

        foreach ($cases as &$case) {
            $case['events'] = $this->uniqueIds($case['events']);
            $token = 'calendar-conformance-'.bin2hex(random_bytes(6));
            $result = $this->inTimezone($case['timezone'], function () use ($case, $token): array {
                [$workspace, $user] = $this->seedEvents($case['events']);
                CalendarFeed::create([
                    'workspace_id' => $workspace->id,
                    'user_id' => $user->id,
                    'name' => $case['feedName'],
                    'token' => $token,
                ]);
                Carbon::setTestNow(Carbon::parse($case['now']));
                try {
                    // The controller's window, computed the way it computes it.
                    $range = [
                        'start' => now()->subDays(30)->format('Y-m-d H:i:s'),
                        'end' => now()->addYear()->format('Y-m-d H:i:s'),
                    ];
                    $content = $this->guarded(fn () => app(CalendarFeedController::class)->feed($token)->getContent());
                } finally {
                    Carbon::setTestNow();
                }

                return [$range, $content];
            });
            [$case['range'], $case['expected']] = $result;
        }

        return [
            'format' => 'opencompany.calendar.ics-feed/v1',
            'description' => 'CalendarFeedController::feed() for a user, byte for byte. `range` is the window the controller derived from `now`.',
            'cases' => $cases,
        ];
    }

    /** @return array<string, mixed> */
    private function importDocument(): array
    {
        $lines = fn (array $lines): string => implode("\r\n", $lines)."\r\n";

        $cases = [
            'minimal-timed-event' => $lines([
                'BEGIN:VCALENDAR', 'VERSION:2.0', 'BEGIN:VEVENT', 'UID:a@example', 'DTSTAMP:20260501T000000Z',
                'DTSTART:20260519T090000Z', 'DTEND:20260519T100000Z', 'SUMMARY:API planning', 'LOCATION:Remote',
                'END:VEVENT', 'END:VCALENDAR',
            ]),
            'all-day-event-with-an-exclusive-end' => $lines([
                'BEGIN:VCALENDAR', 'BEGIN:VEVENT', 'SUMMARY:Launch day', 'DTSTART;VALUE=DATE:20260519',
                'DTEND;VALUE=DATE:20260521', 'DESCRIPTION:Ship\\, then review', 'LOCATION:Remote', 'END:VEVENT', 'END:VCALENDAR',
            ]),
            'all-day-event-without-an-end' => $lines(['BEGIN:VEVENT', 'SUMMARY:Launch day', 'DTSTART;VALUE=DATE:20260519', 'END:VEVENT']),
            'escaped-text' => $lines([
                'BEGIN:VEVENT', 'SUMMARY:Comma\\, semicolon\\; backslash\\\\ and a newline\\nhere', 'DTSTART:20260519T090000Z',
                'DESCRIPTION:\\n\\,\\;\\\\ end', 'LOCATION:A\\, B\\; C\\\\ D', 'END:VEVENT',
            ]),
            'escaped-backslash-before-n-is-not-an-escaped-n' => $lines([
                'BEGIN:VEVENT', 'SUMMARY:Literal \\\\n is not what you think', 'DTSTART:20260519T090000Z', 'END:VEVENT',
            ]),
            'folded-lines-with-crlf-and-with-lf' => implode('', [
                "BEGIN:VCALENDAR\r\n", "BEGIN:VEVENT\r\n", "SUMMARY:Folded over\r\n", " two lines\r\n",
                "DESCRIPTION:Folded\r\n", "\ttogether\r\n", "DTSTART:20260519T0900\r\n", "00Z\r\n", "END:VEVENT\r\n",
                "BEGIN:VEVENT\n", "SUMMARY:Unix folds\n", "  too\n", "DTSTART:20260520T090000Z\n", "END:VEVENT\n",
                "END:VCALENDAR\r\n",
            ]),
            'lowercase-property-names-but-case-sensitive-block-markers' => $lines([
                'begin:vevent', 'summary:Ignored, the marker is case-sensitive', 'dtstart:20260519T090000Z', 'end:vevent',
                'BEGIN:VEVENT', 'summary:Read anyway', 'dtstart;value=date:20260519', 'location:Somewhere', 'END:VEVENT',
            ]),
            'a-later-property-replaces-an-earlier-one' => $lines([
                'BEGIN:VEVENT', 'SUMMARY:First', 'SUMMARY:Second', 'DTSTART:20260519T090000Z', 'DTSTART:20260520T100000Z', 'END:VEVENT',
            ]),
            'events-without-a-title-or-a-usable-start-are-skipped' => $lines([
                'BEGIN:VEVENT', 'SUMMARY:', 'DTSTART:20260519T090000Z', 'END:VEVENT',
                'BEGIN:VEVENT', 'SUMMARY:Kept', 'DTSTART:2026-05-19 09:00:00', 'END:VEVENT',
                'BEGIN:VEVENT', 'SUMMARY:Also kept', 'DTSTART:20260519T090000', 'END:VEVENT',
                'BEGIN:VEVENT', 'SUMMARY:No start at all', 'END:VEVENT',
                'BEGIN:VEVENT', 'SUMMARY:Real event', 'DTSTART:20260519T090000Z', 'END:VEVENT',
            ]),
            'value-date-time-parameter-makes-the-event-all-day' => $lines([
                'BEGIN:VEVENT', 'SUMMARY:Says DATE, means DATE-TIME', 'DTSTART;VALUE=DATE-TIME:20260519T090000Z',
                'DTEND;VALUE=DATE-TIME:20260519T100000Z', 'END:VEVENT',
            ]),
            'an-all-day-event-with-a-timed-end-loses-a-day-from-the-utc-date' => $lines([
                'BEGIN:VEVENT', 'SUMMARY:Odd end', 'DTSTART;VALUE=DATE:20260519', 'DTEND:20260522T120000Z', 'END:VEVENT',
            ]),
            'timezone-identifiers-are-ignored-and-times-read-as-utc' => $lines([
                'BEGIN:VEVENT', 'SUMMARY:Zoned start', 'DTSTART;TZID=Europe/Amsterdam:20260519T090000', 'END:VEVENT',
                'BEGIN:VEVENT', 'SUMMARY:Lower-case z', 'DTSTART:20260519T090000z', 'END:VEVENT',
            ]),
            'impossible-date-times-roll-over' => $lines([
                'BEGIN:VEVENT', 'SUMMARY:February 30th', 'DTSTART:20260230T100000Z', 'END:VEVENT',
                'BEGIN:VEVENT', 'SUMMARY:Hour 24', 'DTSTART:20260519T240000Z', 'END:VEVENT',
                'BEGIN:VEVENT', 'SUMMARY:Minute 60', 'DTSTART:20260519T236000Z', 'END:VEVENT',
                'BEGIN:VEVENT', 'SUMMARY:Month zero', 'DTSTART:20260015T100000Z', 'END:VEVENT',
                'BEGIN:VEVENT', 'SUMMARY:Day zero', 'DTSTART:20260500T100000Z', 'END:VEVENT',
            ]),
            'an-unparsable-end-is-dropped-and-an-empty-end-is-absent' => $lines([
                'BEGIN:VEVENT', 'SUMMARY:Bad end', 'DTSTART:20260519T090000Z', 'DTEND:not-a-date', 'END:VEVENT',
                'BEGIN:VEVENT', 'SUMMARY:Empty end', 'DTSTART:20260519T090000Z', 'DTEND:', 'END:VEVENT',
                'BEGIN:VEVENT', 'SUMMARY:Zero end', 'DTSTART:20260519T090000Z', 'DTEND:0', 'END:VEVENT',
            ]),
            'surrounding-noise-is-ignored' => $lines([
                'BEGIN:VCALENDAR', 'BEGIN:VTIMEZONE', 'TZID:Europe/Amsterdam', 'END:VTIMEZONE',
                'SUMMARY:Outside any event', 'BEGIN:VEVENT', '  SUMMARY:Padded  ', 'no colon here', ':value only',
                'DTSTART : 20260519T090000Z', 'END:VEVENT', 'BEGIN:VEVENT', 'SUMMARY:Nested resets', 'BEGIN:VEVENT',
                'SUMMARY:After the reset', 'DTSTART:20260519T090000Z', 'END:VEVENT', 'END:VCALENDAR',
            ]),
            'unicode-text' => $lines([
                'BEGIN:VEVENT', 'SUMMARY:同步会議 — Réunion ☕', 'DTSTART:20260519T090000Z',
                'DESCRIPTION:Grüße aus München\\, שלום', 'LOCATION:Zürich, Bahnhofstraße 1', 'END:VEVENT',
            ]),
        ];

        $recorded = [];
        foreach ($cases as $name => $content) {
            $recorded[] = [
                'name' => $name,
                'timezone' => 'UTC',
                'ics' => $content,
                // PHP stores the UTC text of a timed DTSTART as-is, which only means the same
                // thing in the one time zone it configures, so the import is recorded there.
                'expected' => $this->inTimezone('UTC', fn () => $this->recordImport($content)),
            ];
        }

        return [
            'format' => 'opencompany.calendar.ics-import/v1',
            'description' => 'ManageCalendarEvents::importIcsContent(): the events an ICS file creates, as stored.',
            'cases' => $recorded,
        ];
    }

    // ---------------------------------------------------------------- recording helpers

    /**
     * Events are keyed by id alone, so every case gets its own leading block in the ids of
     * its events; the rest of the id stays as the case wrote it.
     *
     * @param  array<int, array<string, mixed>>  $events
     * @return array<int, array<string, mixed>>
     */
    private function uniqueIds(array $events): array
    {
        $block = sprintf('%08x', ++$this->idSequence);

        return array_map(fn (array $event): array => [
            ...$event,
            'id' => "{$block}-".substr($event['id'], 9),
        ], $events);
    }

    /**
     * @param  array<string, mixed>  $case
     * @return list<array<string, mixed>>
     */
    private function recordListing(array $case): array
    {
        [$workspace] = $this->seedEvents($case['events']);
        [$start, $end] = $this->bounds($case['range'] ?? null);

        $events = $this->guarded(fn () => app(ManageCalendarEvents::class)->list($workspace, $start, $end));

        return array_map(fn (CalendarEvent $event): array => [
            'id' => $event->id,
            'startAt' => $event->start_at->format('Y-m-d H:i:s'),
            'endAt' => $event->end_at?->format('Y-m-d H:i:s'),
            'isRecurrenceInstance' => (bool) $event->getAttribute('is_recurrence_instance'),
            'originalEventId' => $event->getAttribute('original_event_id'),
        ], $events->all());
    }

    /** @return array<int, array<string, mixed>> */
    private function recordImport(string $content): array
    {
        $workspace = Workspace::create(['name' => 'Conformance import', 'slug' => 'conformance-import-'.bin2hex(random_bytes(4))]);
        $user = User::factory()->create(['type' => 'human']);

        $events = $this->guarded(fn () => app(ManageCalendarEvents::class)->importIcsContent($workspace, $user, $content));

        return array_map(fn (CalendarEvent $event): array => [
            'title' => $event->title,
            'description' => $event->description,
            'location' => $event->location,
            'startAt' => $event->start_at->format('Y-m-d H:i:s'),
            'endAt' => $event->end_at?->format('Y-m-d H:i:s'),
            'allDay' => (bool) $event->all_day,
        ], $events->all());
    }

    /**
     * An event specification as the fixtures carry it: the fields the calendar code reads,
     * with wall-clock strings in the case's time zone.
     *
     * @param  array<string, mixed>  $overrides
     * @return array<string, mixed>
     */
    private function event(string $suffix, string $title, string $startAt, array $overrides = []): array
    {
        return $overrides + [
            'id' => "00000000-0000-4000-8000-0000000000{$suffix}",
            'title' => $title,
            'description' => null,
            'location' => null,
            'startAt' => $startAt,
            'endAt' => null,
            'allDay' => false,
            'recurrenceRule' => null,
            'recurrenceEnd' => null,
            'createdAt' => '2026-05-01 08:00:00',
            'updatedAt' => '2026-05-02 08:00:00',
            'attendees' => [],
        ];
    }

    /**
     * Creates the events of a case in a fresh workspace with the identifiers and timestamps
     * the case names (a fixture needs fixed ones, where a real row gets generated ones), and
     * returns the workspace and the creator.
     *
     * @param  array<int, array<string, mixed>>  $events
     * @return array{0: Workspace, 1: User}
     */
    private function seedEvents(array $events): array
    {
        $workspace = Workspace::create(['name' => 'Conformance', 'slug' => 'conformance-'.bin2hex(random_bytes(4))]);
        $user = User::factory()->create(['type' => 'human']);

        foreach ($events as $spec) {
            // `id` and the timestamps are not mass-assignable; set them the way a factory
            // would, so every run stores exactly the rows the case describes.
            $event = new CalendarEvent;
            $event->forceFill([
                'id' => $spec['id'],
                'workspace_id' => $workspace->id,
                'title' => $spec['title'],
                'description' => $spec['description'],
                'start_at' => $spec['startAt'],
                'end_at' => $spec['endAt'],
                'all_day' => $spec['allDay'],
                'location' => $spec['location'],
                'recurrence_rule' => $spec['recurrenceRule'],
                'recurrence_end' => $spec['recurrenceEnd'],
                'created_by' => $user->id,
                'created_at' => $spec['createdAt'],
                'updated_at' => $spec['updatedAt'],
            ]);
            $event->save();
            foreach ($spec['attendees'] as $attendee) {
                $attendeeUser = User::factory()->create([
                    'type' => 'human',
                    'name' => $attendee['name'],
                    'email' => $attendee['email'],
                ]);
                CalendarEventAttendee::create(['event_id' => $event->id, 'user_id' => $attendeeUser->id, 'status' => 'pending']);
            }
        }

        return [$workspace, $user];
    }

    /**
     * The range bounds as the controller builds them: `Carbon::parse()` of the query string
     * in the application time zone, `null` when the request did not carry the bound.
     *
     * @param  array{start?: ?string, end?: ?string}|null  $range
     * @return array{0: ?Carbon, 1: ?Carbon}
     */
    private function bounds(?array $range): array
    {
        return [
            isset($range['start']) ? Carbon::parse($range['start']) : null,
            isset($range['end']) ? Carbon::parse($range['end']) : null,
        ];
    }

    /**
     * Runs `$callback` with Laravel's production error-handler semantics: every PHP warning
     * becomes an `ErrorException`, which the calendar code catches like any other throwable.
     */
    private function guarded(callable $callback): mixed
    {
        set_error_handler(static function (int $level, string $message, string $file, int $line): bool {
            throw new \ErrorException($message, 0, $level, $file, $line);
        });

        try {
            return $callback();
        } finally {
            restore_error_handler();
        }
    }

    /** Runs `$callback` with PHP's default time zone set to `$timezone`, as the application would be configured. */
    private function inTimezone(string $timezone, callable $callback): mixed
    {
        $previous = date_default_timezone_get();
        date_default_timezone_set($timezone);

        try {
            return $callback();
        } finally {
            date_default_timezone_set($previous);
        }
    }

    /** @param array<string, mixed> $document */
    private static function encode(array $document): string
    {
        return json_encode($document, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_THROW_ON_ERROR)."\n";
    }
}
