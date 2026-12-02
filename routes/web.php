<?php

use App\Http\Controllers\Api\CalendarFeedController;
use App\Http\Controllers\ProfileController;
use App\Http\Controllers\SetupController;
use App\Http\Controllers\TelegramLinkController;
use App\Models\User;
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

// Telegram Mini Apps authenticate through signed Bot API init data inside the
// page, so this shell stays public while all data and mutations go through
// /api/telegram/mini-app/* verification endpoints.
Route::get('/telegram/mini-app', function () {
    return Inertia::render('Telegram/MiniApp', [
        'workspaceId' => request()->query('workspace_id'),
        'initialPanel' => request()->query('panel', 'settings'),
        'targetId' => request()->query('target_id'),
    ]);
})->name('telegram.mini-app');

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
            return Inertia::render('Chat');
        })->name('chat');

        // Tasks (cases - discrete work items agents work on)
        Route::get('/tasks', function () {
            return Inertia::render('Tasks');
        })->name('tasks');

        Route::get('/tasks/analytics', function () {
            return Inertia::render('Tasks/Analytics');
        })->name('tasks.analytics');

        Route::get('/tasks/{id}', function () {
            return Inertia::render('Tasks/Show', [
                'taskId' => request()->route('id'),
            ]);
        })->whereUuid('id')->name('tasks.show');

        // Lists (kanban boards)
        Route::get('/lists', function () {
            return Inertia::render('Lists');
        })->name('lists');

        // Documents
        Route::get('/docs', function () {
            return Inertia::render('Docs');
        })->name('docs');

        // Files
        Route::get('/files', function () {
            return Inertia::render('Files');
        })->name('files');

        // Activity
        Route::get('/activity', function () {
            return Inertia::render('Activity');
        })->name('activity');

        // Approvals
        Route::get('/approvals', function () {
            return Inertia::render('Approvals');
        })->name('approvals');
        Route::get('/approvals/{id}', function () {
            return Inertia::render('Approvals/Show', [
                'approvalId' => request()->route('id'),
            ]);
        })->whereUuid('id')->name('approvals.show');

        // Routines (Inertia is frozen: renamed from Automation, no new pages)
        Route::get('/routines/create', function () {
            return Inertia::render('Routines/Create');
        })->name('routines.create');

        Route::get('/routines/{id}/edit', function () {
            return Inertia::render('Routines/Edit', [
                'routineId' => request()->route('id'),
            ]);
        })->name('routines.edit');

        Route::get('/routines', function () {
            return Inertia::render('Routines');
        })->name('routines');

        // Organization
        Route::get('/org', function () {
            return Inertia::render('Org');
        })->name('org');

        // Settings (admin-only enforced in frontend + API)
        Route::get('/settings', function () {
            return Inertia::render('Settings');
        })->name('settings');

        // Integrations (admin-only enforced in frontend + API)
        Route::get('/integrations', function () {
            return Inertia::render('Integrations');
        })->name('integrations');

        // Developer tools catalog
        Route::get('/developer/tools', function () {
            return Inertia::render('Developer/Tools');
        })->name('developer.tools');

        // Capability-empty mruby console
        Route::get('/developer/code-console', function () {
            return Inertia::render('Developer/CodeConsole');
        })->name('developer.code-console');

        // Calendar
        Route::get('/calendar', function () {
            return Inertia::render('Calendar');
        })->name('calendar');

        // Tables
        Route::get('/tables', function () {
            return Inertia::render('Tables');
        })->name('tables');

        Route::get('/tables/{id}', function () {
            return Inertia::render('Tables/Show', [
                'tableId' => request()->route('id'),
            ]);
        })->name('tables.show');

        // Agent detail
        Route::get('/agent/{id}', function () {
            return Inertia::render('Agent/Show', [
                'id' => request()->route('id'),
            ]);
        })->name('agent.show');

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
        Route::get('/profile/{id}', function () {
            $id = request()->route('id');
            $user = User::findOrFail($id);
            $slug = request()->route('workspace_slug');
            if ($user->type === 'agent') {
                return redirect("/w/{$slug}/agent/{$id}");
            }

            return Inertia::render('Profile/Show', ['id' => $id]);
        })->name('profile.show');

        Route::get('/profile', [ProfileController::class, 'edit'])->name('profile.edit');
        Route::patch('/profile', [ProfileController::class, 'update'])->name('profile.update');
        Route::delete('/profile', [ProfileController::class, 'destroy'])->name('profile.destroy');
    });

require __DIR__.'/auth.php';
