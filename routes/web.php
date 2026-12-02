<?php

use App\Domain\Accounts\Application\SpaLinks;
use App\Domain\Authorization\Application\AuthorizationService;
use App\Domain\People\Application\WorkspacePeople;
use App\Http\Controllers\Api\CalendarFeedController;
use App\Http\Controllers\ProfileController;
use App\Http\Controllers\SetupController;
use App\Http\Controllers\TelegramLinkController;
use App\Http\Controllers\WorkSpaRedirectController;
use App\Http\Middleware\HandleInertiaRequests;
use App\Models\WorkspaceInvitation;
use Illuminate\Support\Facades\Broadcast;
use Illuminate\Support\Facades\Route;
use Inertia\Inertia;

// Broadcast routes for WebSocket authentication
Broadcast::routes(['middleware' => ['web', 'auth']]);

// Public calendar feed (no auth — uses token)
Route::get('/cal/{token}.ics', [CalendarFeedController::class, 'feed']);

// Telegram identity linking starts from /link in chat and completes after
// normal web auth plus a signed, short-lived interaction token.
Route::get('/telegram/link/{token}', TelegramLinkController::class)
    ->middleware(['auth', 'verified', 'signed', 'throttle:6,1'])
    ->name('telegram.link.claim');

// The Telegram WebView loads a separate static entry. Data requests carry the
// signed launch credential independently of the browser session.
$miniAppPath = SpaLinks::path('telegram/mini-app');
if ($miniAppPath !== '/telegram/mini-app') {
    Route::get('/telegram/mini-app', function () {
        $query = request()->server('QUERY_STRING');

        return redirect(SpaLinks::path('telegram/mini-app').($query ? '?'.$query : ''), 302);
    })->name('telegram.mini-app');
}

Route::get($miniAppPath, function () {
    $entry = public_path(ltrim(SpaLinks::path('telegram.html'), '/'));
    abort_unless(is_file($entry), 404);

    return response()->file($entry, ['Cache-Control' => 'no-cache']);
})->withoutMiddleware('web')->name($miniAppPath === '/telegram/mini-app' ? 'telegram.mini-app' : 'spa.telegram.mini-app');

// The SPA is a static entry document. API v1 owns all settings and session
// data, so a deep link serves exactly the same bytes as the SPA's root.
Route::get('/next/{path?}', function () {
    $index = public_path('next/index.html');
    abort_unless(is_file($index), 404);

    return response()->file($index, ['Cache-Control' => 'no-cache']);
})->where('path', '.*')->withoutMiddleware('web');

// First-time setup (outside workspace prefix)
Route::get('/setup', function () {
    // If workspaces already exist and user is logged in, redirect to home
    if (auth()->check() && auth()->user()->workspaces()->exists()) {
        return redirect()->route('home');
    }

    return Inertia::render('Workspace/Setup');
})->name('setup');

Route::post('/setup', [SetupController::class, 'store']);

// Invitation acceptance (outside workspace prefix)
Route::get('/invite/{token}', function (string $token) {
    $invitation = WorkspaceInvitation::where('token', $token)
        ->with(['workspace:id,name,slug', 'inviter:id,name'])
        ->firstOrFail();

    return Inertia::render('Workspace/Invite', [
        'invitation' => $invitation,
        'token' => $token,
    ]);
})->name('invite.accept');

// Create new workspace (authenticated, outside workspace prefix)
Route::middleware(['auth', 'verified'])->get('/create-workspace', function () {
    return Inertia::render('Workspace/Create');
})->name('workspace.create');

// Root redirect to user's current workspace
Route::middleware(['auth', 'verified'])->get('/', function () {
    $user = auth()->user();
    $workspace = $user->workspaces()->first();

    if (! $workspace) {
        return redirect()->route('setup');
    }

    // Chat is the authenticated landing page (the old Dashboard page was removed
    // per docs/PRODUCT_DIRECTION.md "Nuclear decisions"); go straight there to
    // avoid an extra redirect hop through the workspace root.
    return redirect()->route('chat', ['workspace_slug' => $workspace->slug]);
})->name('home');

// All workspace-scoped routes
Route::middleware(['auth', 'verified', 'resolve.workspace'])
    ->prefix('w/{workspace_slug}')
    ->group(function () {
        // Keep pre-port bookmarks and their query strings valid at the SPA mount.
        $redirectToSpa = static function (string $area) {
            $slug = rawurlencode(workspace()->slug);
            $query = request()->server('QUERY_STRING');

            return redirect(SpaLinks::path("w/{$slug}/{$area}").($query ? '?'.$query : ''), 302);
        };

        // Workspace root and the legacy /dashboard URL redirect to chat, which is
        // the authenticated landing page. The Dashboard Inertia page was deleted
        // (Inertia is frozen); these redirects only keep old bookmarks/links from
        // 404ing. Do not reintroduce a page render here.
        Route::get('/', function () {
            return redirect()->route('chat', ['workspace_slug' => request()->route('workspace_slug')]);
        });

        Route::get('/dashboard', function () {
            return redirect()->route('chat', ['workspace_slug' => request()->route('workspace_slug')]);
        });

        // Chat
        Route::get('/chat', function () {
            $base = rtrim((string) config('app.spa_base_path'), '/');
            $slug = rawurlencode(workspace()->slug);
            $query = request()->getQueryString();

            return redirect($base."/w/{$slug}/chat".($query === null ? '' : '?'.$query));
        })->name('chat');

        // Tasks (cases - discrete work items agents work on)
        Route::get('/tasks', WorkSpaRedirectController::class)->name('tasks');

        Route::get('/tasks/analytics', WorkSpaRedirectController::class)->name('tasks.analytics');

        Route::get('/tasks/{id}', WorkSpaRedirectController::class)->whereUuid('id')->name('tasks.show');

        // Preserve these named workspace URLs while callers migrate to the SPA.
        $redirectTablesAndLists = static function () {
            $target = SpaLinks::path(request()->path());
            $query = request()->server('QUERY_STRING');

            // Full-page visits receive a 302. An Inertia visit needs the
            // location response so the legacy client performs a full navigation.
            return Inertia::location($target.($query ? '?'.$query : ''));
        };
        Route::get('/lists', $redirectTablesAndLists)->name('lists');

        // Keep old Docs links and shortcuts working during the SPA migration.
        // Skip the Inertia asset version check here so it cannot overwrite
        // the redirect destination with the old URL.
        Route::get('/docs', function () {
            $slug = rawurlencode((string) request()->route('workspace_slug'));
            $path = SpaLinks::path("w/{$slug}/docs");
            $query = (string) request()->server('QUERY_STRING', '');
            $destination = $path.($query === '' ? '' : '?'.$query);

            // A plain visit redirects with 302. Inertia links need the
            // protocol handoff so the browser loads the SPA as a new page.
            return Inertia::location(redirect()->to($destination));
        })->withoutMiddleware(HandleInertiaRequests::class)->name('docs');

        // Bookmarks keep their original query bytes. Inertia navigation uses
        // a location response so the old client leaves its application shell.
        $redirectFilesCalendar = static fn () => Inertia::location(SpaLinks::path(request()->getRequestUri()));
        Route::get('/files', $redirectFilesCalendar)->name('files');

        // Activity
        Route::get('/activity', WorkSpaRedirectController::class)->name('activity');

        // Approvals
        Route::get('/approvals', WorkSpaRedirectController::class)->name('approvals');
        Route::get('/approvals/{id}', WorkSpaRedirectController::class)->whereUuid('id')->name('approvals.show');

        // Bookmarks receive a 302. Inertia links need a full navigation to leave
        // their client shell. Both paths preserve the original query bytes.
        $redirectRoutinesDev = static fn () => Inertia::location(SpaLinks::path(request()->getRequestUri()));
        Route::get('/routines/create', $redirectRoutinesDev)->name('routines.create');
        Route::get('/routines/{id}/edit', $redirectRoutinesDev)->name('routines.edit');
        Route::get('/routines', $redirectRoutinesDev)->name('routines');

        // Organization
        Route::get('/org', fn () => $redirectToSpa('org'))->name('org');

        // A bookmark receives a 302. A legacy Inertia link must leave its
        // shell even when it carries an older asset version.
        Route::get('/settings', function (AuthorizationService $authorization) {
            $authorization->authorize(request()->user(), 'settings.read', workspace());

            return Inertia::location(SpaLinks::path(request()->getRequestUri()));
        })->withoutMiddleware(HandleInertiaRequests::class)->name('settings');

        // Integrations (admin-only enforced in frontend + API)
        Route::get('/integrations', function () {
            return Inertia::render('Integrations');
        })->name('integrations');

        Route::get('/developer/tools', $redirectRoutinesDev)->name('developer.tools');
        Route::get('/developer/code-console', $redirectRoutinesDev)->name('developer.code-console');

        // Calendar
        Route::get('/calendar', $redirectFilesCalendar)->name('calendar');

        Route::get('/tables', $redirectTablesAndLists)->name('tables');
        Route::get('/tables/{id}', $redirectTablesAndLists)->name('tables.show');

        // Agent detail
        Route::get('/agent/{id}', fn (string $workspace_slug, string $id) => $redirectToSpa('agent/'.rawurlencode($id)))
            ->name('agent.show');

        // Messages (DM) - Redirect to unified chat
        Route::get('/messages', function () {
            $slug = request()->route('workspace_slug');

            return redirect("/w/{$slug}/chat");
        })->name('messages.index');

        Route::get('/messages/{id}', function () {
            $slug = request()->route('workspace_slug');
            $id = request()->route('id');

            return redirect("/w/{$slug}/chat?dm=".$id);
        })->name('messages.show');

        // Profile pages
        Route::get('/profile/{id}', function (WorkspacePeople $people, string $workspace_slug, string $id) use ($redirectToSpa) {
            $workspace = workspace();
            if ($workspace->agents()->whereKey($id)->exists()) {
                return $redirectToSpa('agent/'.rawurlencode($id));
            }

            $people->query($workspace)->findOrFail($id);

            return $redirectToSpa('profile/'.rawurlencode($id));
        })->name('profile.show');

        Route::get('/profile', fn () => $redirectToSpa('profile'))->name('profile.edit');
        Route::patch('/profile', [ProfileController::class, 'update'])->name('profile.update');
        Route::delete('/profile', [ProfileController::class, 'destroy'])->name('profile.destroy');
    });

require __DIR__.'/auth.php';
