// GENERATED CODE - DO NOT MODIFY BY HAND
// coverage:ignore-file
// ignore_for_file: type=lint
// ignore_for_file: unused_element, deprecated_member_use, deprecated_member_use_from_same_package, use_function_type_syntax_for_parameters, unnecessary_const, avoid_init_to_null, invalid_override_different_default_values_named, prefer_expression_function_bodies, annotate_overrides, invalid_annotation_target, unnecessary_question_mark

part of 'files.dart';

// **************************************************************************
// FreezedGenerator
// **************************************************************************

// dart format off
T _$identity<T>(T value) => value;
/// @nodoc
mixin _$TransferEvent {

 String get jobId; String get peer; String get name;
/// Create a copy of TransferEvent
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$TransferEventCopyWith<TransferEvent> get copyWith => _$TransferEventCopyWithImpl<TransferEvent>(this as TransferEvent, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is TransferEvent&&(identical(other.jobId, jobId) || other.jobId == jobId)&&(identical(other.peer, peer) || other.peer == peer)&&(identical(other.name, name) || other.name == name));
}


@override
int get hashCode => Object.hash(runtimeType,jobId,peer,name);

@override
String toString() {
  return 'TransferEvent(jobId: $jobId, peer: $peer, name: $name)';
}


}

/// @nodoc
abstract mixin class $TransferEventCopyWith<$Res>  {
  factory $TransferEventCopyWith(TransferEvent value, $Res Function(TransferEvent) _then) = _$TransferEventCopyWithImpl;
@useResult
$Res call({
 String jobId, String peer, String name
});




}
/// @nodoc
class _$TransferEventCopyWithImpl<$Res>
    implements $TransferEventCopyWith<$Res> {
  _$TransferEventCopyWithImpl(this._self, this._then);

  final TransferEvent _self;
  final $Res Function(TransferEvent) _then;

/// Create a copy of TransferEvent
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') @override $Res call({Object? jobId = null,Object? peer = null,Object? name = null,}) {
  return _then(_self.copyWith(
jobId: null == jobId ? _self.jobId : jobId // ignore: cast_nullable_to_non_nullable
as String,peer: null == peer ? _self.peer : peer // ignore: cast_nullable_to_non_nullable
as String,name: null == name ? _self.name : name // ignore: cast_nullable_to_non_nullable
as String,
  ));
}

}


/// Adds pattern-matching-related methods to [TransferEvent].
extension TransferEventPatterns on TransferEvent {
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

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( TransferEvent_Progress value)?  progress,TResult Function( TransferEvent_Done value)?  done,TResult Function( TransferEvent_Failed value)?  failed,TResult Function( TransferEvent_Rejected value)?  rejected,required TResult orElse(),}){
final _that = this;
switch (_that) {
case TransferEvent_Progress() when progress != null:
return progress(_that);case TransferEvent_Done() when done != null:
return done(_that);case TransferEvent_Failed() when failed != null:
return failed(_that);case TransferEvent_Rejected() when rejected != null:
return rejected(_that);case _:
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

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( TransferEvent_Progress value)  progress,required TResult Function( TransferEvent_Done value)  done,required TResult Function( TransferEvent_Failed value)  failed,required TResult Function( TransferEvent_Rejected value)  rejected,}){
final _that = this;
switch (_that) {
case TransferEvent_Progress():
return progress(_that);case TransferEvent_Done():
return done(_that);case TransferEvent_Failed():
return failed(_that);case TransferEvent_Rejected():
return rejected(_that);}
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

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( TransferEvent_Progress value)?  progress,TResult? Function( TransferEvent_Done value)?  done,TResult? Function( TransferEvent_Failed value)?  failed,TResult? Function( TransferEvent_Rejected value)?  rejected,}){
final _that = this;
switch (_that) {
case TransferEvent_Progress() when progress != null:
return progress(_that);case TransferEvent_Done() when done != null:
return done(_that);case TransferEvent_Failed() when failed != null:
return failed(_that);case TransferEvent_Rejected() when rejected != null:
return rejected(_that);case _:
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

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( String jobId,  String peer,  String name,  BigInt bytes,  BigInt total)?  progress,TResult Function( String jobId,  String peer,  String name,  BigInt bytes)?  done,TResult Function( String jobId,  String peer,  String name,  String reason)?  failed,TResult Function( String jobId,  String peer,  String name,  String reason)?  rejected,required TResult orElse(),}) {final _that = this;
switch (_that) {
case TransferEvent_Progress() when progress != null:
return progress(_that.jobId,_that.peer,_that.name,_that.bytes,_that.total);case TransferEvent_Done() when done != null:
return done(_that.jobId,_that.peer,_that.name,_that.bytes);case TransferEvent_Failed() when failed != null:
return failed(_that.jobId,_that.peer,_that.name,_that.reason);case TransferEvent_Rejected() when rejected != null:
return rejected(_that.jobId,_that.peer,_that.name,_that.reason);case _:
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

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( String jobId,  String peer,  String name,  BigInt bytes,  BigInt total)  progress,required TResult Function( String jobId,  String peer,  String name,  BigInt bytes)  done,required TResult Function( String jobId,  String peer,  String name,  String reason)  failed,required TResult Function( String jobId,  String peer,  String name,  String reason)  rejected,}) {final _that = this;
switch (_that) {
case TransferEvent_Progress():
return progress(_that.jobId,_that.peer,_that.name,_that.bytes,_that.total);case TransferEvent_Done():
return done(_that.jobId,_that.peer,_that.name,_that.bytes);case TransferEvent_Failed():
return failed(_that.jobId,_that.peer,_that.name,_that.reason);case TransferEvent_Rejected():
return rejected(_that.jobId,_that.peer,_that.name,_that.reason);}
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

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( String jobId,  String peer,  String name,  BigInt bytes,  BigInt total)?  progress,TResult? Function( String jobId,  String peer,  String name,  BigInt bytes)?  done,TResult? Function( String jobId,  String peer,  String name,  String reason)?  failed,TResult? Function( String jobId,  String peer,  String name,  String reason)?  rejected,}) {final _that = this;
switch (_that) {
case TransferEvent_Progress() when progress != null:
return progress(_that.jobId,_that.peer,_that.name,_that.bytes,_that.total);case TransferEvent_Done() when done != null:
return done(_that.jobId,_that.peer,_that.name,_that.bytes);case TransferEvent_Failed() when failed != null:
return failed(_that.jobId,_that.peer,_that.name,_that.reason);case TransferEvent_Rejected() when rejected != null:
return rejected(_that.jobId,_that.peer,_that.name,_that.reason);case _:
  return null;

}
}

}

/// @nodoc


class TransferEvent_Progress extends TransferEvent {
  const TransferEvent_Progress({required this.jobId, required this.peer, required this.name, required this.bytes, required this.total}): super._();
  

@override final  String jobId;
@override final  String peer;
@override final  String name;
 final  BigInt bytes;
 final  BigInt total;

/// Create a copy of TransferEvent
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$TransferEvent_ProgressCopyWith<TransferEvent_Progress> get copyWith => _$TransferEvent_ProgressCopyWithImpl<TransferEvent_Progress>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is TransferEvent_Progress&&(identical(other.jobId, jobId) || other.jobId == jobId)&&(identical(other.peer, peer) || other.peer == peer)&&(identical(other.name, name) || other.name == name)&&(identical(other.bytes, bytes) || other.bytes == bytes)&&(identical(other.total, total) || other.total == total));
}


@override
int get hashCode => Object.hash(runtimeType,jobId,peer,name,bytes,total);

@override
String toString() {
  return 'TransferEvent.progress(jobId: $jobId, peer: $peer, name: $name, bytes: $bytes, total: $total)';
}


}

/// @nodoc
abstract mixin class $TransferEvent_ProgressCopyWith<$Res> implements $TransferEventCopyWith<$Res> {
  factory $TransferEvent_ProgressCopyWith(TransferEvent_Progress value, $Res Function(TransferEvent_Progress) _then) = _$TransferEvent_ProgressCopyWithImpl;
@override @useResult
$Res call({
 String jobId, String peer, String name, BigInt bytes, BigInt total
});




}
/// @nodoc
class _$TransferEvent_ProgressCopyWithImpl<$Res>
    implements $TransferEvent_ProgressCopyWith<$Res> {
  _$TransferEvent_ProgressCopyWithImpl(this._self, this._then);

  final TransferEvent_Progress _self;
  final $Res Function(TransferEvent_Progress) _then;

/// Create a copy of TransferEvent
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? jobId = null,Object? peer = null,Object? name = null,Object? bytes = null,Object? total = null,}) {
  return _then(TransferEvent_Progress(
jobId: null == jobId ? _self.jobId : jobId // ignore: cast_nullable_to_non_nullable
as String,peer: null == peer ? _self.peer : peer // ignore: cast_nullable_to_non_nullable
as String,name: null == name ? _self.name : name // ignore: cast_nullable_to_non_nullable
as String,bytes: null == bytes ? _self.bytes : bytes // ignore: cast_nullable_to_non_nullable
as BigInt,total: null == total ? _self.total : total // ignore: cast_nullable_to_non_nullable
as BigInt,
  ));
}


}

/// @nodoc


class TransferEvent_Done extends TransferEvent {
  const TransferEvent_Done({required this.jobId, required this.peer, required this.name, required this.bytes}): super._();
  

@override final  String jobId;
@override final  String peer;
@override final  String name;
 final  BigInt bytes;

/// Create a copy of TransferEvent
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$TransferEvent_DoneCopyWith<TransferEvent_Done> get copyWith => _$TransferEvent_DoneCopyWithImpl<TransferEvent_Done>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is TransferEvent_Done&&(identical(other.jobId, jobId) || other.jobId == jobId)&&(identical(other.peer, peer) || other.peer == peer)&&(identical(other.name, name) || other.name == name)&&(identical(other.bytes, bytes) || other.bytes == bytes));
}


@override
int get hashCode => Object.hash(runtimeType,jobId,peer,name,bytes);

@override
String toString() {
  return 'TransferEvent.done(jobId: $jobId, peer: $peer, name: $name, bytes: $bytes)';
}


}

/// @nodoc
abstract mixin class $TransferEvent_DoneCopyWith<$Res> implements $TransferEventCopyWith<$Res> {
  factory $TransferEvent_DoneCopyWith(TransferEvent_Done value, $Res Function(TransferEvent_Done) _then) = _$TransferEvent_DoneCopyWithImpl;
@override @useResult
$Res call({
 String jobId, String peer, String name, BigInt bytes
});




}
/// @nodoc
class _$TransferEvent_DoneCopyWithImpl<$Res>
    implements $TransferEvent_DoneCopyWith<$Res> {
  _$TransferEvent_DoneCopyWithImpl(this._self, this._then);

  final TransferEvent_Done _self;
  final $Res Function(TransferEvent_Done) _then;

/// Create a copy of TransferEvent
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? jobId = null,Object? peer = null,Object? name = null,Object? bytes = null,}) {
  return _then(TransferEvent_Done(
jobId: null == jobId ? _self.jobId : jobId // ignore: cast_nullable_to_non_nullable
as String,peer: null == peer ? _self.peer : peer // ignore: cast_nullable_to_non_nullable
as String,name: null == name ? _self.name : name // ignore: cast_nullable_to_non_nullable
as String,bytes: null == bytes ? _self.bytes : bytes // ignore: cast_nullable_to_non_nullable
as BigInt,
  ));
}


}

/// @nodoc


class TransferEvent_Failed extends TransferEvent {
  const TransferEvent_Failed({required this.jobId, required this.peer, required this.name, required this.reason}): super._();
  

@override final  String jobId;
@override final  String peer;
@override final  String name;
 final  String reason;

/// Create a copy of TransferEvent
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$TransferEvent_FailedCopyWith<TransferEvent_Failed> get copyWith => _$TransferEvent_FailedCopyWithImpl<TransferEvent_Failed>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is TransferEvent_Failed&&(identical(other.jobId, jobId) || other.jobId == jobId)&&(identical(other.peer, peer) || other.peer == peer)&&(identical(other.name, name) || other.name == name)&&(identical(other.reason, reason) || other.reason == reason));
}


@override
int get hashCode => Object.hash(runtimeType,jobId,peer,name,reason);

@override
String toString() {
  return 'TransferEvent.failed(jobId: $jobId, peer: $peer, name: $name, reason: $reason)';
}


}

/// @nodoc
abstract mixin class $TransferEvent_FailedCopyWith<$Res> implements $TransferEventCopyWith<$Res> {
  factory $TransferEvent_FailedCopyWith(TransferEvent_Failed value, $Res Function(TransferEvent_Failed) _then) = _$TransferEvent_FailedCopyWithImpl;
@override @useResult
$Res call({
 String jobId, String peer, String name, String reason
});




}
/// @nodoc
class _$TransferEvent_FailedCopyWithImpl<$Res>
    implements $TransferEvent_FailedCopyWith<$Res> {
  _$TransferEvent_FailedCopyWithImpl(this._self, this._then);

  final TransferEvent_Failed _self;
  final $Res Function(TransferEvent_Failed) _then;

/// Create a copy of TransferEvent
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? jobId = null,Object? peer = null,Object? name = null,Object? reason = null,}) {
  return _then(TransferEvent_Failed(
jobId: null == jobId ? _self.jobId : jobId // ignore: cast_nullable_to_non_nullable
as String,peer: null == peer ? _self.peer : peer // ignore: cast_nullable_to_non_nullable
as String,name: null == name ? _self.name : name // ignore: cast_nullable_to_non_nullable
as String,reason: null == reason ? _self.reason : reason // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class TransferEvent_Rejected extends TransferEvent {
  const TransferEvent_Rejected({required this.jobId, required this.peer, required this.name, required this.reason}): super._();
  

@override final  String jobId;
@override final  String peer;
@override final  String name;
 final  String reason;

/// Create a copy of TransferEvent
/// with the given fields replaced by the non-null parameter values.
@override @JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$TransferEvent_RejectedCopyWith<TransferEvent_Rejected> get copyWith => _$TransferEvent_RejectedCopyWithImpl<TransferEvent_Rejected>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is TransferEvent_Rejected&&(identical(other.jobId, jobId) || other.jobId == jobId)&&(identical(other.peer, peer) || other.peer == peer)&&(identical(other.name, name) || other.name == name)&&(identical(other.reason, reason) || other.reason == reason));
}


@override
int get hashCode => Object.hash(runtimeType,jobId,peer,name,reason);

@override
String toString() {
  return 'TransferEvent.rejected(jobId: $jobId, peer: $peer, name: $name, reason: $reason)';
}


}

/// @nodoc
abstract mixin class $TransferEvent_RejectedCopyWith<$Res> implements $TransferEventCopyWith<$Res> {
  factory $TransferEvent_RejectedCopyWith(TransferEvent_Rejected value, $Res Function(TransferEvent_Rejected) _then) = _$TransferEvent_RejectedCopyWithImpl;
@override @useResult
$Res call({
 String jobId, String peer, String name, String reason
});




}
/// @nodoc
class _$TransferEvent_RejectedCopyWithImpl<$Res>
    implements $TransferEvent_RejectedCopyWith<$Res> {
  _$TransferEvent_RejectedCopyWithImpl(this._self, this._then);

  final TransferEvent_Rejected _self;
  final $Res Function(TransferEvent_Rejected) _then;

/// Create a copy of TransferEvent
/// with the given fields replaced by the non-null parameter values.
@override @pragma('vm:prefer-inline') $Res call({Object? jobId = null,Object? peer = null,Object? name = null,Object? reason = null,}) {
  return _then(TransferEvent_Rejected(
jobId: null == jobId ? _self.jobId : jobId // ignore: cast_nullable_to_non_nullable
as String,peer: null == peer ? _self.peer : peer // ignore: cast_nullable_to_non_nullable
as String,name: null == name ? _self.name : name // ignore: cast_nullable_to_non_nullable
as String,reason: null == reason ? _self.reason : reason // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

// dart format on
