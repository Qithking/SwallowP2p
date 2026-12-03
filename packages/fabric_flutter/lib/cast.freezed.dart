// GENERATED CODE - DO NOT MODIFY BY HAND
// coverage:ignore-file
// ignore_for_file: type=lint
// ignore_for_file: unused_element, deprecated_member_use, deprecated_member_use_from_same_package, use_function_type_syntax_for_parameters, unnecessary_const, avoid_init_to_null, invalid_override_different_default_values_named, prefer_expression_function_bodies, annotate_overrides, invalid_annotation_target, unnecessary_question_mark

part of 'cast.dart';

// **************************************************************************
// FreezedGenerator
// **************************************************************************

// dart format off
T _$identity<T>(T value) => value;
/// @nodoc
mixin _$CastEventDto {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is CastEventDto);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'CastEventDto()';
}


}

/// @nodoc
class $CastEventDtoCopyWith<$Res>  {
$CastEventDtoCopyWith(CastEventDto _, $Res Function(CastEventDto) __);
}


/// Adds pattern-matching-related methods to [CastEventDto].
extension CastEventDtoPatterns on CastEventDto {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( CastEventDto_ViewerJoined value)?  viewerJoined,TResult Function( CastEventDto_ViewerLeft value)?  viewerLeft,TResult Function( CastEventDto_WatchEnded value)?  watchEnded,TResult Function( CastEventDto_ProviderError value)?  providerError,required TResult orElse(),}){
final _that = this;
switch (_that) {
case CastEventDto_ViewerJoined() when viewerJoined != null:
return viewerJoined(_that);case CastEventDto_ViewerLeft() when viewerLeft != null:
return viewerLeft(_that);case CastEventDto_WatchEnded() when watchEnded != null:
return watchEnded(_that);case CastEventDto_ProviderError() when providerError != null:
return providerError(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( CastEventDto_ViewerJoined value)  viewerJoined,required TResult Function( CastEventDto_ViewerLeft value)  viewerLeft,required TResult Function( CastEventDto_WatchEnded value)  watchEnded,required TResult Function( CastEventDto_ProviderError value)  providerError,}){
final _that = this;
switch (_that) {
case CastEventDto_ViewerJoined():
return viewerJoined(_that);case CastEventDto_ViewerLeft():
return viewerLeft(_that);case CastEventDto_WatchEnded():
return watchEnded(_that);case CastEventDto_ProviderError():
return providerError(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( CastEventDto_ViewerJoined value)?  viewerJoined,TResult? Function( CastEventDto_ViewerLeft value)?  viewerLeft,TResult? Function( CastEventDto_WatchEnded value)?  watchEnded,TResult? Function( CastEventDto_ProviderError value)?  providerError,}){
final _that = this;
switch (_that) {
case CastEventDto_ViewerJoined() when viewerJoined != null:
return viewerJoined(_that);case CastEventDto_ViewerLeft() when viewerLeft != null:
return viewerLeft(_that);case CastEventDto_WatchEnded() when watchEnded != null:
return watchEnded(_that);case CastEventDto_ProviderError() when providerError != null:
return providerError(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( String peer)?  viewerJoined,TResult Function( String peer)?  viewerLeft,TResult Function( String peer,  String reason)?  watchEnded,TResult Function( String message)?  providerError,required TResult orElse(),}) {final _that = this;
switch (_that) {
case CastEventDto_ViewerJoined() when viewerJoined != null:
return viewerJoined(_that.peer);case CastEventDto_ViewerLeft() when viewerLeft != null:
return viewerLeft(_that.peer);case CastEventDto_WatchEnded() when watchEnded != null:
return watchEnded(_that.peer,_that.reason);case CastEventDto_ProviderError() when providerError != null:
return providerError(_that.message);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( String peer)  viewerJoined,required TResult Function( String peer)  viewerLeft,required TResult Function( String peer,  String reason)  watchEnded,required TResult Function( String message)  providerError,}) {final _that = this;
switch (_that) {
case CastEventDto_ViewerJoined():
return viewerJoined(_that.peer);case CastEventDto_ViewerLeft():
return viewerLeft(_that.peer);case CastEventDto_WatchEnded():
return watchEnded(_that.peer,_that.reason);case CastEventDto_ProviderError():
return providerError(_that.message);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( String peer)?  viewerJoined,TResult? Function( String peer)?  viewerLeft,TResult? Function( String peer,  String reason)?  watchEnded,TResult? Function( String message)?  providerError,}) {final _that = this;
switch (_that) {
case CastEventDto_ViewerJoined() when viewerJoined != null:
return viewerJoined(_that.peer);case CastEventDto_ViewerLeft() when viewerLeft != null:
return viewerLeft(_that.peer);case CastEventDto_WatchEnded() when watchEnded != null:
return watchEnded(_that.peer,_that.reason);case CastEventDto_ProviderError() when providerError != null:
return providerError(_that.message);case _:
  return null;

}
}

}

/// @nodoc


class CastEventDto_ViewerJoined extends CastEventDto {
  const CastEventDto_ViewerJoined({required this.peer}): super._();
  

/// 观众设备代码
 final  String peer;

/// Create a copy of CastEventDto
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$CastEventDto_ViewerJoinedCopyWith<CastEventDto_ViewerJoined> get copyWith => _$CastEventDto_ViewerJoinedCopyWithImpl<CastEventDto_ViewerJoined>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is CastEventDto_ViewerJoined&&(identical(other.peer, peer) || other.peer == peer));
}


@override
int get hashCode => Object.hash(runtimeType,peer);

@override
String toString() {
  return 'CastEventDto.viewerJoined(peer: $peer)';
}


}

/// @nodoc
abstract mixin class $CastEventDto_ViewerJoinedCopyWith<$Res> implements $CastEventDtoCopyWith<$Res> {
  factory $CastEventDto_ViewerJoinedCopyWith(CastEventDto_ViewerJoined value, $Res Function(CastEventDto_ViewerJoined) _then) = _$CastEventDto_ViewerJoinedCopyWithImpl;
@useResult
$Res call({
 String peer
});




}
/// @nodoc
class _$CastEventDto_ViewerJoinedCopyWithImpl<$Res>
    implements $CastEventDto_ViewerJoinedCopyWith<$Res> {
  _$CastEventDto_ViewerJoinedCopyWithImpl(this._self, this._then);

  final CastEventDto_ViewerJoined _self;
  final $Res Function(CastEventDto_ViewerJoined) _then;

/// Create a copy of CastEventDto
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? peer = null,}) {
  return _then(CastEventDto_ViewerJoined(
peer: null == peer ? _self.peer : peer // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class CastEventDto_ViewerLeft extends CastEventDto {
  const CastEventDto_ViewerLeft({required this.peer}): super._();
  

/// 观众设备代码
 final  String peer;

/// Create a copy of CastEventDto
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$CastEventDto_ViewerLeftCopyWith<CastEventDto_ViewerLeft> get copyWith => _$CastEventDto_ViewerLeftCopyWithImpl<CastEventDto_ViewerLeft>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is CastEventDto_ViewerLeft&&(identical(other.peer, peer) || other.peer == peer));
}


@override
int get hashCode => Object.hash(runtimeType,peer);

@override
String toString() {
  return 'CastEventDto.viewerLeft(peer: $peer)';
}


}

/// @nodoc
abstract mixin class $CastEventDto_ViewerLeftCopyWith<$Res> implements $CastEventDtoCopyWith<$Res> {
  factory $CastEventDto_ViewerLeftCopyWith(CastEventDto_ViewerLeft value, $Res Function(CastEventDto_ViewerLeft) _then) = _$CastEventDto_ViewerLeftCopyWithImpl;
@useResult
$Res call({
 String peer
});




}
/// @nodoc
class _$CastEventDto_ViewerLeftCopyWithImpl<$Res>
    implements $CastEventDto_ViewerLeftCopyWith<$Res> {
  _$CastEventDto_ViewerLeftCopyWithImpl(this._self, this._then);

  final CastEventDto_ViewerLeft _self;
  final $Res Function(CastEventDto_ViewerLeft) _then;

/// Create a copy of CastEventDto
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? peer = null,}) {
  return _then(CastEventDto_ViewerLeft(
peer: null == peer ? _self.peer : peer // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class CastEventDto_WatchEnded extends CastEventDto {
  const CastEventDto_WatchEnded({required this.peer, required this.reason}): super._();
  

/// 共享方设备代码
 final  String peer;
/// 结束原因（中文短语，UI 展示）
 final  String reason;

/// Create a copy of CastEventDto
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$CastEventDto_WatchEndedCopyWith<CastEventDto_WatchEnded> get copyWith => _$CastEventDto_WatchEndedCopyWithImpl<CastEventDto_WatchEnded>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is CastEventDto_WatchEnded&&(identical(other.peer, peer) || other.peer == peer)&&(identical(other.reason, reason) || other.reason == reason));
}


@override
int get hashCode => Object.hash(runtimeType,peer,reason);

@override
String toString() {
  return 'CastEventDto.watchEnded(peer: $peer, reason: $reason)';
}


}

/// @nodoc
abstract mixin class $CastEventDto_WatchEndedCopyWith<$Res> implements $CastEventDtoCopyWith<$Res> {
  factory $CastEventDto_WatchEndedCopyWith(CastEventDto_WatchEnded value, $Res Function(CastEventDto_WatchEnded) _then) = _$CastEventDto_WatchEndedCopyWithImpl;
@useResult
$Res call({
 String peer, String reason
});




}
/// @nodoc
class _$CastEventDto_WatchEndedCopyWithImpl<$Res>
    implements $CastEventDto_WatchEndedCopyWith<$Res> {
  _$CastEventDto_WatchEndedCopyWithImpl(this._self, this._then);

  final CastEventDto_WatchEnded _self;
  final $Res Function(CastEventDto_WatchEnded) _then;

/// Create a copy of CastEventDto
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? peer = null,Object? reason = null,}) {
  return _then(CastEventDto_WatchEnded(
peer: null == peer ? _self.peer : peer // ignore: cast_nullable_to_non_nullable
as String,reason: null == reason ? _self.reason : reason // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class CastEventDto_ProviderError extends CastEventDto {
  const CastEventDto_ProviderError({required this.message}): super._();
  

/// 错误描述（TCC 授权引导等）
 final  String message;

/// Create a copy of CastEventDto
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$CastEventDto_ProviderErrorCopyWith<CastEventDto_ProviderError> get copyWith => _$CastEventDto_ProviderErrorCopyWithImpl<CastEventDto_ProviderError>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is CastEventDto_ProviderError&&(identical(other.message, message) || other.message == message));
}


@override
int get hashCode => Object.hash(runtimeType,message);

@override
String toString() {
  return 'CastEventDto.providerError(message: $message)';
}


}

/// @nodoc
abstract mixin class $CastEventDto_ProviderErrorCopyWith<$Res> implements $CastEventDtoCopyWith<$Res> {
  factory $CastEventDto_ProviderErrorCopyWith(CastEventDto_ProviderError value, $Res Function(CastEventDto_ProviderError) _then) = _$CastEventDto_ProviderErrorCopyWithImpl;
@useResult
$Res call({
 String message
});




}
/// @nodoc
class _$CastEventDto_ProviderErrorCopyWithImpl<$Res>
    implements $CastEventDto_ProviderErrorCopyWith<$Res> {
  _$CastEventDto_ProviderErrorCopyWithImpl(this._self, this._then);

  final CastEventDto_ProviderError _self;
  final $Res Function(CastEventDto_ProviderError) _then;

/// Create a copy of CastEventDto
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? message = null,}) {
  return _then(CastEventDto_ProviderError(
message: null == message ? _self.message : message // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

// dart format on
