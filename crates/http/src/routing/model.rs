use std::any::type_name;
use std::future::Future;
use std::ops::{Deref, DerefMut};

use axum::extract::FromRequestParts;
use http::request::Parts;
use serde::de::DeserializeOwned;

use super::CurrentRoute;
use super::params::parse;
use crate::OrAbort;
use crate::error::{Error, Result};

/// A record that a route parameter names, such as the post in `/posts/{post}`.
///
/// Implement this trait to take the record as a handler argument with [`Bound`], or to find it
/// with [`Request::model`](crate::http::Request::model). `#[model]` implements it for database
/// models. For other types, implement it yourself:
///
/// ```no_run
/// # #[derive(Clone)] pub struct Post { pub id: i64, pub title: String }
/// # pub struct Posts;
/// # impl Posts { async fn find(&self, id: i64) -> laravel::Result<Option<Post>> { Ok(None) } }
/// use laravel::routing::{Bound, RouteModel};
///
/// impl RouteModel for Post {
///     const PARAMETER: &'static str = "post";
///     type Key = i64;
///
///     async fn find(id: i64) -> laravel::Result<Option<Self>> {
///         laravel::resolve::<Posts>().await?.find(id).await
///     }
/// }
///
/// // GET /posts/{post}
/// pub async fn show(Bound(post): Bound<Post>) -> String {
///     post.title
/// }
/// ```
///
/// A request finds each record once. [`Bound`], `Request::model`, and a form type's
/// [`authorize`](crate::validation::ValidatesRequest::authorize) share the record that whichever
/// runs first finds.
pub trait RouteModel: Clone + Send + Sync + 'static {
    /// The route parameter that [`Bound`] finds the record by, such as `"post"` for
    /// `/posts/{post}`.
    const PARAMETER: &'static str;

    /// The type of the parameter's value, such as `i64` or `String`.
    type Key: DeserializeOwned + Send + 'static;

    /// The record with this key, or `None` when no record has it.
    ///
    /// # Errors
    ///
    /// Fails when the record can't be looked up, such as when the database is down.
    fn find(key: Self::Key) -> impl Future<Output = Result<Option<Self>>> + Send;

    /// The record that `param` names, among the records owned by `parents`, which are the
    /// parameters before it. By default, this parses the key and calls [`find`](Self::find), and
    /// fails under a parent, because it can't tell which records the parent owns. `#[model]`
    /// narrows the search by the model's relationships, and finds the record by the field the
    /// route names, as `{post:slug}` does.
    #[doc(hidden)]
    fn __find_in_route<'a>(
        param: &'a __Parameter,
        parents: &'a [__Parameter],
    ) -> impl Future<Output = Result<Option<Self>>> + Send + 'a {
        let key = match parents.last() {
            Some(parent) => Err(crate::error::fail(format!(
                "can't scope `{{{}}}` to `{{{}}}`: `{}` isn't a `#[model]`, so no relationship says which parent \
                 owns it. Take a `Nested` in the handler, or call `without_scoped_bindings()` on the route",
                param.name,
                parent.name,
                type_name::<Self>(),
            ))),
            None => route_key::<Self>(param),
        };

        async move { Self::find(key?).await }
    }
}

/// A route parameter, and the field that route model binding uses to find its record when the
/// route names one, as `{post:slug}` names `slug`.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct __Parameter {
    pub name: String,
    pub value: String,
    pub field: Option<String>,
}

/// The key that `param` holds, for a record that is found by its key alone.
fn route_key<T: RouteModel>(param: &__Parameter) -> Result<T::Key> {
    match &param.field {
        Some(field) => Err(crate::error::fail(format!(
            "can't find a `{}` by `{field}`: only a `#[model]` is found by the field a route names, as in \
             `{{post:slug}}`",
            type_name::<T>()
        ))),
        None => parse::<T::Key>(&[(param.name.clone(), param.value.clone())], |error| {
            format!(
                "the `{}` route parameter doesn't fit `{}`: {error}",
                param.name,
                type_name::<T::Key>()
            )
        }),
    }
}

/// A handler argument that holds the record named by the route's [`RouteModel::PARAMETER`]. It
/// dereferences to the record.
///
/// A key that doesn't parse, such as `/posts/laravel` for an `i64` key, responds with a `404`, and so
/// does a key that names no record. An error from [`RouteModel::find`] becomes the response.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Bound<T>(pub T);

impl<T: RouteModel, S: Send + Sync> FromRequestParts<S> for Bound<T> {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self> {
        find(parts, T::PARAMETER).await.map(Self)
    }
}

impl<T> Deref for Bound<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for Bound<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

/// A record that belongs to a `P`, so that a route can bind it inside its parent with
/// [`Nested`], as `/users/{user}/posts/{post}` binds a post inside its user.
///
/// `#[model]` implements this trait from a `#[belongs_to]` relationship. For other types, and
/// for other relationships, implement it yourself:
///
/// ```no_run
/// # use laravel::routing::RouteModel;
/// # #[derive(Clone)] pub struct User { pub id: i64 }
/// # #[derive(Clone)] pub struct Post { pub id: i64, pub user_id: i64 }
/// # impl RouteModel for User {
/// #     const PARAMETER: &'static str = "user";
/// #     type Key = i64;
/// #     async fn find(id: i64) -> laravel::Result<Option<Self>> { Ok(None) }
/// # }
/// # impl RouteModel for Post {
/// #     const PARAMETER: &'static str = "post";
/// #     type Key = i64;
/// #     async fn find(id: i64) -> laravel::Result<Option<Self>> { Ok(None) }
/// # }
/// use laravel::routing::{ChildOf, Nested};
///
/// impl ChildOf<User> for Post {
///     async fn find_in(user: &User, id: i64) -> laravel::Result<Option<Self>> {
///         Ok(Self::find(id).await?.filter(|post| post.user_id == user.id))
///     }
/// }
///
/// // GET /users/{user}/posts/{post}
/// pub async fn show(Nested(user, post): Nested<User, Post>) -> String {
///     format!("{} / {}", user.id, post.id)
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "a route can't bind a `{Self}` inside a `{P}`: nothing says how a `{Self}` belongs to a `{P}`",
    label = "`{Self}` isn't a `ChildOf<{P}>`",
    note = "give `{Self}` one `#[belongs_to]` relationship to `{P}`, or implement `ChildOf<{P}>` for `{Self}`"
)]
pub trait ChildOf<P: RouteModel>: RouteModel {
    /// The record with this key among the records that `parent` owns, or `None` when `parent`
    /// owns no record with it.
    ///
    /// # Errors
    ///
    /// Fails when the record can't be looked up, such as when the database is down.
    fn find_in(parent: &P, key: Self::Key) -> impl Future<Output = Result<Option<Self>>> + Send;

    /// The record that `param` names among the records that `parent` owns. By default, this
    /// parses the key and calls [`find_in`](Self::find_in). `#[model]` also finds the record by
    /// the field the route names, as `{post:slug}` does.
    #[doc(hidden)]
    fn __find_in_parent<'a>(
        parent: &'a P,
        param: &'a __Parameter,
    ) -> impl Future<Output = Result<Option<Self>>> + Send + 'a {
        let key = route_key::<Self>(param);

        async move { Self::find_in(parent, key?).await }
    }
}

/// A handler argument that holds the `P` and the `C` that a route names, where the `C` belongs
/// to the `P`.
///
/// The handler only compiles when `C` is a [`ChildOf<P>`], so the child is always found among
/// its parent's records, whether or not the route calls
/// [`scope_bindings`](crate::routing::Route::scope_bindings). A child that the parent doesn't own
/// responds with a `404`, as a missing record does.
///
/// The route must name the parent's parameter before the child's, though not right before it:
/// `/users/{user}/{locale}/posts/{post}` binds a `Nested<User, Post>` too.
///
/// A handler that nests a record in a parent it doesn't belong to doesn't compile:
///
/// ```compile_fail,E0277
/// # use laravel::routing::{Nested, RouteModel, Router};
/// # #[derive(Clone)] pub struct Team;
/// # #[derive(Clone)] pub struct Post;
/// # impl RouteModel for Team {
/// #     const PARAMETER: &'static str = "team";
/// #     type Key = i64;
/// #     async fn find(id: i64) -> laravel::Result<Option<Self>> { Ok(None) }
/// # }
/// # impl RouteModel for Post {
/// #     const PARAMETER: &'static str = "post";
/// #     type Key = i64;
/// #     async fn find(id: i64) -> laravel::Result<Option<Self>> { Ok(None) }
/// # }
/// // `Post` isn't a `ChildOf<Team>`.
/// async fn show(Nested(_team, _post): Nested<Team, Post>) {}
///
/// fn routes(route: &mut Router) {
///     route.get("/teams/{team}/posts/{post}", show);
/// }
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Nested<P, C>(pub P, pub C);

impl<P: RouteModel, C: ChildOf<P>, S: Send + Sync> FromRequestParts<S> for Nested<P, C> {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self> {
        let param = nested(parts, P::PARAMETER, C::PARAMETER, type_name::<C>())?;
        let parent: P = find(parts, P::PARAMETER).await?;
        let child = C::__find_in_parent(&parent, &param).await?.or_abort(404)?;

        Ok(Self(parent, child))
    }
}

/// The route's `child` parameter, which must follow its `parent` parameter. `model` names the
/// type to find, for error messages.
fn nested(parts: &Parts, parent: &str, child: &str, model: &str) -> Result<__Parameter> {
    CurrentRoute::with_from_parts(parts, |route| {
        let position = |name: &str| route.params().iter().position(|(param, _)| param == name);
        match (position(parent), position(child)) {
            (Some(parent), Some(index)) if parent < index => {
                let (name, value) = &route.params()[index];
                Ok(__Parameter {
                    name: name.clone(),
                    value: value.clone(),
                    field: route.field(name).map(str::to_owned),
                })
            }
            _ => Err(crate::error::fail(format!(
                "can't find a `{model}` inside its parent: the route needs a `{{{parent}}}` parameter before a \
                 `{{{child}}}` parameter"
            ))),
        }
    })
    .ok_or_else(|| crate::error::fail(format!("can't find a `{model}`: no route has matched")))?
}

/// The `T` that the route parameter `name` holds the key of, found once per request.
///
/// # Errors
///
/// Fails when no route matched, the parameter is missing, loading the model fails, or no record
/// exists.
pub async fn find<T: RouteModel>(parts: &Parts, name: &str) -> Result<T> {
    let (param, parents) = located(parts, name, type_name::<T>())?;

    find_at(&param, &parents).await
}

/// The route parameter `name`, and the parameters before it when the route scopes its binding to
/// them. `model` names the type to find, for error messages. This function isn't generic, so it
/// compiles once for every model.
fn located(parts: &Parts, name: &str, model: &str) -> Result<(__Parameter, Vec<__Parameter>)> {
    CurrentRoute::with_from_parts(parts, |route| {
        let mut params: Vec<__Parameter> = route
            .params()
            .iter()
            .map(|(name, value)| __Parameter {
                name: name.clone(),
                value: value.clone(),
                field: route.field(name).map(str::to_owned),
            })
            .collect();
        let Some(index) = params.iter().position(|param| param.name == name) else {
            return Err(crate::error::fail(format!(
                "can't find a `{model}`: the route has no `{name}` parameter; to find it by another parameter, \
                 call `request.model(\"...\")`"
            )));
        };
        let param = params.remove(index);
        params.truncate(index);
        if !route.scopes_binding(&param) {
            params.clear();
        } else if let Some(unscoped) = params.iter().rposition(|parent| !route.scopes_binding(parent)) {
            // Stop the ancestor chain at the nearest parent that binds independently...
            params.drain(..unscoped);
        }

        Ok((param, params))
    })
    .ok_or_else(|| crate::error::fail(format!("can't find a `{model}`: no route has matched")))?
}

/// The `T` that `param` names, among the records owned by `parents`, which are the parameters
/// before it.
///
/// # Errors
///
/// Fails with a `404` when no matching record exists, or when loading the model fails.
pub async fn find_at<T: RouteModel>(param: &__Parameter, parents: &[__Parameter]) -> Result<T> {
    let found = crate::once_for((param.clone(), parents.to_vec()), |(param, parents)| async move {
        T::__find_in_route(&param, &parents).await
    })
    .await?;

    found.or_abort(404)
}
