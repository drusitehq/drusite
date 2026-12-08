// SPDX-License-Identifier: AGPL-3.0-or-later

//! macOS: `UNUserNotificationCenter`. It needs the app's bundle (a binary run on its own has no
//! bundle identifier, and the center would throw), so without one there are no notifications.
//!
//! Objective-C calls through objc2: its few `unsafe` parts are the delegate's registration and
//! the framework's constant strings.

#![allow(unsafe_code)]

use std::sync::OnceLock;
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{ClassType, define_class, msg_send};
use objc2_foundation::{NSArray, NSBundle, NSError, NSSet, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationAction, UNNotificationActionOptions, UNNotificationCategory,
    UNNotificationCategoryOptions, UNNotificationDefaultActionIdentifier,
    UNNotificationDismissActionIdentifier, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSettings, UNNotificationSound,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};

use super::Handler;
use crate::notify::{Note, Permission, actions};

static HANDLER: OnceLock<Handler> = OnceLock::new();

/// The delegate, kept for as long as the app runs (the center holds it weakly).
struct Kept(#[allow(dead_code)] Retained<Delegate>);
// SAFETY: the delegate has no state; it's only kept alive here, never used from Rust.
unsafe impl Send for Kept {}
unsafe impl Sync for Kept {}
static DELEGATE: OnceLock<Kept> = OnceLock::new();

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "DrusiteNotificationDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        /// Shown even while Drusite is in front: a reminder matters whatever's open.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            done: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            // Banner, List, Sound.
            done.call((UNNotificationPresentationOptions(
                (1 << 4) | (1 << 3) | (1 << 1),
            ),));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            done: &block2::DynBlock<dyn Fn()>,
        ) {
            let id = response.notification().request().identifier().to_string();
            let action = response.actionIdentifier().to_string();
            // SAFETY: the framework's constant strings.
            let (default, dismiss) = unsafe {
                (
                    UNNotificationDefaultActionIdentifier.to_string(),
                    UNNotificationDismissActionIdentifier.to_string(),
                )
            };
            let action = if action == default {
                "open".to_owned()
            } else if action == dismiss {
                "dismiss".to_owned()
            } else {
                action
            };
            if let Some(handler) = HANDLER.get() {
                handler(id, action);
            }
            done.call(());
        }
    }
);

/// Whether this process can use the center: it runs from an app bundle.
fn bundled() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some()
        && NSBundle::mainBundle()
            .bundlePath()
            .to_string()
            .ends_with(".app")
}

pub(super) fn init(handler: Handler) {
    let _ = HANDLER.set(handler);
    if !bundled() {
        return;
    }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::class(), new] };
    center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    let _ = DELEGATE.set(Kept(delegate));
    // The buttons of meeting reminders. Join and Transcribe bring Drusite forward.
    let category = |id: &str| {
        let buttons: Vec<Retained<UNNotificationAction>> = actions(id)
            .iter()
            .map(|(action, title)| {
                let forward = if *action == "snooze" { 0 } else { 1 << 2 };
                UNNotificationAction::actionWithIdentifier_title_options(
                    &NSString::from_str(action),
                    &NSString::from_str(title),
                    UNNotificationActionOptions(forward),
                )
            })
            .collect();
        UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
            &NSString::from_str(id),
            &NSArray::from_retained_slice(&buttons),
            &NSArray::new(),
            // Tell the delegate about Dismiss too.
            UNNotificationCategoryOptions(1 << 0),
        )
    };
    let categories = NSSet::from_retained_slice(&[category("meeting"), category("meeting-nolink")]);
    center.setNotificationCategories(&categories);
}

pub(super) fn permission() -> Permission {
    if !bundled() {
        return Permission::Unsupported;
    }
    let (tx, rx) = mpsc::channel();
    let block = RcBlock::new(move |settings: std::ptr::NonNull<UNNotificationSettings>| {
        // SAFETY: the framework hands a valid settings object for the call.
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        let _ = tx.send(status);
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .getNotificationSettingsWithCompletionHandler(&block);
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(UNAuthorizationStatus::Authorized | UNAuthorizationStatus::Provisional) => {
            Permission::Granted
        }
        Ok(UNAuthorizationStatus::Denied) => Permission::Denied,
        Ok(_) => Permission::Prompt,
        Err(_) => Permission::Unsupported,
    }
}

pub(super) fn request_permission() -> Permission {
    if !bundled() {
        return Permission::Unsupported;
    }
    let (tx, rx) = mpsc::channel();
    let block = RcBlock::new(move |granted: Bool, error: *mut NSError| {
        // SAFETY: the framework hands a valid error or null for the call.
        if let Some(e) = unsafe { error.as_ref() } {
            eprintln!(
                "drusite: notifications not allowed: {}",
                e.localizedDescription()
            );
        } else if !granted.as_bool() {
            eprintln!("drusite: notifications not allowed");
        }
        let _ = tx.send(());
    });
    // Alert, Sound.
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions((1 << 2) | (1 << 1)),
            &block,
        );
    // The person answers the system's prompt: give them time.
    let _ = rx.recv_timeout(Duration::from_secs(300));
    permission()
}

pub(super) fn show(note: &Note) -> crate::Result<()> {
    if !bundled() {
        return Ok(());
    }
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&note.title));
    content.setBody(&NSString::from_str(&note.body));
    content.setCategoryIdentifier(&NSString::from_str(&note.kind));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(&note.id),
        &content,
        None,
    );
    UNUserNotificationCenter::currentNotificationCenter()
        .addNotificationRequest_withCompletionHandler(&request, None);
    Ok(())
}

pub(super) fn withdraw(id: &str) {
    if !bundled() {
        return;
    }
    let ids = NSArray::from_retained_slice(&[NSString::from_str(id)]);
    let center = UNUserNotificationCenter::currentNotificationCenter();
    center.removeDeliveredNotificationsWithIdentifiers(&ids);
    center.removePendingNotificationRequestsWithIdentifiers(&ids);
}
